//! Graph IDs are local vector indices. Public identities always use source paths.
use super::{
    BitRange, CrossingEvidence, CrossingKind, Dependency, Direction, EdgeKind, HardwareError,
    Result, Role, Signal, SourceLocation, check,
};
use crate::CancellationToken;
use std::collections::BTreeMap;

#[derive(Debug, Default)]
pub(super) struct Graph {
    pub ids: BTreeMap<String, usize>,
    pub nodes: Vec<Node>,
    pub edges: Vec<Edge>,
    pub sites: Vec<Site>,
    pub channels: Vec<Channel>,
}

#[derive(Debug)]
pub(super) struct Node {
    pub signal: Signal,
    pub incoming: Vec<usize>,
    pub outgoing: Vec<usize>,
    pub top_port: bool,
    pub external: bool,
    /// Synchronous read ports have a distinct traversal cut from ordinary registers.
    pub synchronous_read: bool,
    pub clock: Option<usize>,
    pub reset: Option<usize>,
    /// Whole-net copies alone can be followed as clock or reset aliases.
    pub alias: Option<usize>,
}

#[derive(Debug)]
pub(super) struct Channel {
    pub from: usize,
    pub to: usize,
    pub clock: usize,
    pub kind: CrossingKind,
    pub evidence: CrossingEvidence,
    pub site: usize,
}

#[derive(Debug)]
pub(super) struct Site {
    pub source: Option<SourceLocation>,
    pub expansions: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Endpoint {
    pub node: usize,
    pub bits: BitRange,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Edge {
    pub from: Option<Endpoint>,
    pub to: Option<Endpoint>,
    pub kind: EdgeKind,
    pub role: Role,
    pub site: usize,
    /// Corresponding offsets on the two ranges carry the same dependency.
    pub aligned: bool,
}

impl BitRange {
    pub(super) fn whole(width: u32) -> Self {
        Self {
            low: 0,
            high: width - 1,
            dynamic: false,
        }
    }

    pub(super) fn overlap(self, other: Self) -> Option<Self> {
        let low = self.low.max(other.low);
        let high = self.high.min(other.high);
        (low <= high).then_some(Self {
            low,
            high,
            dynamic: self.dynamic || other.dynamic,
        })
    }

    pub(super) fn width(self) -> u32 {
        self.high.saturating_sub(self.low).saturating_add(1)
    }

    pub(super) fn project(self, part: Self) -> Result<Self> {
        if part.high >= self.width() || part.low > part.high {
            return Err(HardwareError::InvalidDesign(format!(
                "selection [{}:{}] outside {}-bit signal",
                part.high,
                part.low,
                self.width()
            )));
        }
        if self.dynamic {
            return Ok(self);
        }
        Ok(Self {
            low: self.low + part.low,
            high: self.low + part.high,
            dynamic: part.dynamic,
        })
    }
}

impl Edge {
    pub fn endpoints(&self, direction: Direction) -> (Option<Endpoint>, Option<Endpoint>) {
        match direction {
            Direction::Upstream => (self.to, self.from),
            Direction::Downstream => (self.from, self.to),
        }
    }

    /// None means disjoint. Some(None) is a terminal, such as a constant.
    pub fn follow(&self, bits: BitRange, direction: Direction) -> Option<Option<Endpoint>> {
        let (this, peer) = self.endpoints(direction);
        let local = this?.bits;
        let intersection = local.overlap(bits)?;
        Some(peer.map(|mut peer| {
            if self.aligned
                && !local.dynamic
                && !peer.bits.dynamic
                && local.width() == peer.bits.width()
            {
                let low = peer.bits.low + (intersection.low - local.low);
                let high = peer.bits.low + (intersection.high - local.low);
                peer.bits = BitRange {
                    low,
                    high,
                    dynamic: intersection.dynamic,
                };
            }
            peer
        }))
    }

    pub fn is_data(&self) -> bool {
        !matches!(
            self.role,
            Role::Clock | Role::Reset | Role::ResetValue | Role::Message
        )
    }
}

impl Graph {
    pub fn add(&mut self, signal: Signal, top_port: bool, external: bool) -> Result<usize> {
        if self.nodes.len() >= 65_536 {
            return Err(HardwareError::LimitExceeded("signal count"));
        }
        let id = self.nodes.len();
        self.nodes.push(Node {
            signal,
            incoming: Vec::new(),
            outgoing: Vec::new(),
            top_port,
            external,
            synchronous_read: false,
            clock: None,
            reset: None,
            alias: None,
        });
        Ok(id)
    }

    // Connections use vector indices, so returned fields and child locals can
    // be disambiguated once, after materializing all active declarations.
    pub fn finalize_paths(&mut self) -> Result<()> {
        syl_elab::specialization::qualify_local_paths(self.nodes.iter_mut().map(|n| {
            (
                &mut n.signal.id,
                n.signal.name.as_str(),
                n.signal.source.as_ref().map(|s| s.byte_start),
            )
        }))
        .map_err(HardwareError::InvalidDesign)?;
        self.ids = self
            .nodes
            .iter()
            .enumerate()
            .map(|(id, node)| (node.signal.id.clone(), id))
            .collect();
        Ok(())
    }

    pub fn name(&self, id: usize) -> &str {
        &self.nodes[id].signal.id
    }

    pub fn whole(&self, node: usize) -> Endpoint {
        Endpoint {
            node,
            bits: BitRange::whole(self.nodes[node].signal.width),
        }
    }

    pub fn connect(&mut self, edge: Edge) -> Result<()> {
        if self.edges.len() >= 262_144 {
            return Err(HardwareError::LimitExceeded("dependency count"));
        }
        let index = self.edges.len();
        if let Some(from) = edge.from {
            self.nodes[from.node].outgoing.push(index);
        }
        if let Some(to) = edge.to {
            let node = &mut self.nodes[to.node];
            node.incoming.push(index);
            node.synchronous_read |= edge.kind == EdgeKind::MemoryRead;
        }
        self.edges.push(edge);
        Ok(())
    }

    pub fn incident(&self, id: usize, direction: Direction) -> &[usize] {
        match direction {
            Direction::Upstream => &self.nodes[id].incoming,
            Direction::Downstream => &self.nodes[id].outgoing,
        }
    }

    pub fn describe(&self, id: usize, token: &CancellationToken) -> Result<Signal> {
        self.describe_range(id, 0..usize::MAX, token)
    }

    /// Direct dependencies are ordered by drivers, then consumers. Slice
    /// adjacency lists before allocating any dependency descriptions.
    pub fn describe_range(
        &self,
        id: usize,
        mut range: std::ops::Range<usize>,
        token: &CancellationToken,
    ) -> Result<Signal> {
        check(token)?;
        let mut signal = self.nodes[id].signal.clone();
        for (direction, list) in [
            (Direction::Upstream, &mut signal.drivers),
            (Direction::Downstream, &mut signal.consumers),
        ] {
            let edges = self.incident(id, direction);
            let local = range.start.min(edges.len())..range.end.min(edges.len());
            range = range.start.saturating_sub(edges.len())..range.end.saturating_sub(edges.len());
            for &index in &edges[local] {
                check(token)?;
                let edge = &self.edges[index];
                let site = &self.sites[edge.site];
                let (this, peer) = edge.endpoints(direction);
                list.push(Dependency {
                    signal: peer.map(|p| self.name(p.node).to_owned()),
                    kind: edge.kind,
                    role: edge.role,
                    bits: this.expect("adjacent edge has this endpoint").bits,
                    related_bits: peer.map(|p| p.bits),
                    source: site.source.clone(),
                    expansions: site.expansions.clone(),
                });
            }
        }
        Ok(signal)
    }
}
