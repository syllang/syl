//! Launch domains stop at storage. Structural latency instead traverses the
//! register data inputs, counting a boundary only after every predecessor is
//! known. A graph that cannot be exhausted in dependency order has feedback.
use super::{
    Crossing, CrossingEvidence, CrossingKind, Direction, EdgeKind, HardwareError, Latency,
    LatencyReason as Reason, Result, SignalKind, check,
    graph::{Endpoint, Graph},
};
use crate::CancellationToken;
use std::collections::{BTreeMap, BTreeSet, VecDeque};

pub(super) fn analyze(graph: &mut Graph, token: &CancellationToken) -> Result<Vec<Crossing>> {
    let roots = aliases(graph, token)?;
    for channel in &graph.channels {
        if channel.evidence == CrossingEvidence::TrustedExtern {
            graph.nodes[channel.to].clock = Some(channel.clock);
        }
    }
    for id in 0..graph.nodes.len() {
        let node = &graph.nodes[id];
        let reset = node
            .reset
            .or_else(|| node.signal.reset.as_ref().map(|_| id));
        if let Some(reset) = reset {
            let name = graph.name(roots[reset]).to_owned();
            if let Some(config) = &mut graph.nodes[id].signal.reset {
                config.signal = name;
            }
        }
        graph.nodes[id].clock = graph.nodes[id].clock.map(|clock| roots[clock]);
    }
    let mut analysis = Analysis {
        graph,
        token,
        remaining: 2_000_000,
        ids: BTreeMap::new(),
        states: Vec::new(),
    };
    analysis.dependencies(&roots)?;
    analysis.propagate_clocks()?;
    let crossings = analysis.crossings(&roots)?;
    analysis.latencies()?;
    let states = analysis.states;
    for (id, state) in states.iter().take(graph.nodes.len()).enumerate() {
        check(token)?;
        let mut clocks = state
            .clocks
            .iter()
            .map(|&clock| graph.name(clock).to_owned())
            .collect::<Vec<_>>();
        clocks.sort();
        let signal = &mut graph.nodes[id].signal;
        signal.clocks = clocks;
        signal.unknown_clock = state.unknown;
        signal.latency = state
            .latency
            .unwrap_or_else(|| Latency::unknown(Reason::Feedback));
    }
    Ok(crossings)
}

// Canonicalize control copies through generated wires and module boundaries.
// Path compression keeps long alias chains linear.
fn aliases(graph: &Graph, token: &CancellationToken) -> Result<Vec<usize>> {
    let mut roots = vec![usize::MAX; graph.nodes.len()];
    let mut chain = Vec::new();
    for id in 0..roots.len() {
        let mut next = id;
        while roots[next] == usize::MAX {
            check(token)?;
            chain.push(next);
            if chain.len() > graph.nodes.len() {
                return Err(HardwareError::InvalidDesign(format!(
                    "control alias cycle through `{}`",
                    graph.name(next)
                )));
            }
            let Some(source) = graph.nodes[next].alias else {
                roots[next] = next;
                break;
            };
            next = source;
        }
        for target in chain.drain(..) {
            roots[target] = roots[next];
        }
    }
    Ok(roots)
}

struct State {
    value: Endpoint,
    inputs: Vec<usize>,
    outputs: Vec<usize>,
    clocks: BTreeSet<usize>,
    unknown: bool,
    cut: bool,
    latency: Option<Latency>,
}

struct Analysis<'a> {
    graph: &'a Graph,
    token: &'a CancellationToken,
    remaining: usize,
    ids: BTreeMap<Endpoint, usize>,
    states: Vec<State>,
}

impl Analysis<'_> {
    fn charge(&mut self) -> Result<()> {
        check(self.token)?;
        self.remaining = self
            .remaining
            .checked_sub(1)
            .ok_or(HardwareError::LimitExceeded("analysis work"))?;
        Ok(())
    }

    fn state(&mut self, value: Endpoint) -> Result<usize> {
        if let Some(&id) = self.ids.get(&value) {
            return Ok(id);
        }
        if self.states.len() >= 131_072 {
            return Err(HardwareError::LimitExceeded("packed interval count"));
        }
        let id = self.states.len();
        self.ids.insert(value, id);
        self.states.push(State {
            value,
            inputs: Vec::new(),
            outputs: Vec::new(),
            clocks: BTreeSet::new(),
            cut: false,
            unknown: false,
            latency: None,
        });
        Ok(id)
    }

    fn dependencies(&mut self, roots: &[usize]) -> Result<()> {
        // Whole-signal state IDs coincide with node IDs. Additional projected
        // states are created on demand, never one vertex per bit of a wide bus.
        for id in 0..self.graph.nodes.len() {
            check(self.token)?;
            self.state(self.graph.whole(id))?;
        }
        let mut id = 0;
        while id < self.states.len() {
            self.charge()?;
            let endpoint = self.states[id].value;
            let node = &self.graph.nodes[endpoint.node];
            let mut inputs = Vec::new();
            let mut constant = false;
            let mut memory = node.signal.kind == SignalKind::Memory;
            for &index in &node.incoming {
                self.charge()?;
                let edge = &self.graph.edges[index];
                if !edge.is_data() {
                    continue;
                }
                let Some(upstream) = edge.follow(endpoint.bits, Direction::Upstream) else {
                    continue;
                };
                memory |= edge.kind == EdgeKind::MemoryRead;
                if let Some(value) = upstream {
                    inputs.push(self.state(value)?);
                } else {
                    constant = true;
                }
            }
            inputs.sort_unstable();
            inputs.dedup();
            for &input in &inputs {
                self.states[input].outputs.push(id);
            }
            let state = &mut self.states[id];
            let control =
                node.signal.is_clock || (node.signal.reset.is_some() && node.reset.is_none());
            let external = node.external && node.signal.kind == SignalKind::Output;
            let input = node.top_port && node.signal.kind == SignalKind::Input;
            let bidirectional = node.signal.kind == SignalKind::Inout;
            if node.signal.is_clock {
                state.clocks.insert(roots[endpoint.node]);
            } else if let Some(clock) = node.clock {
                state.clocks.insert(clock);
            }
            state.cut = node.clock.is_some() || control || external || bidirectional;
            state.unknown = !control
                && node.clock.is_none()
                && (input || external || bidirectional || (inputs.is_empty() && !constant));
            state.latency = if control {
                Some(Latency::unknown(Reason::Control))
            } else if memory {
                Some(Latency::unknown(Reason::Memory))
            } else if external {
                Some(Latency::unknown(Reason::Opaque))
            } else if bidirectional {
                Some(Latency::unknown(Reason::Bidirectional))
            } else if endpoint.bits.dynamic {
                Some(Latency::unknown(Reason::DynamicSelection))
            } else if input {
                Some(Latency::fixed(0))
            } else if inputs.is_empty() {
                Some(Latency::unknown(if constant {
                    Reason::Constant
                } else {
                    Reason::Undriven
                }))
            } else {
                None
            };
            state.inputs = inputs;
            id += 1;
        }
        Ok(())
    }

    fn propagate_clocks(&mut self) -> Result<()> {
        let mut queue = VecDeque::new();
        for (id, state) in self.states.iter().enumerate() {
            for &clock in &state.clocks {
                queue.push_back((id, Some(clock)));
            }
            if state.unknown {
                queue.push_back((id, None));
            }
        }
        while let Some((id, clock)) = queue.pop_front() {
            for index in 0..self.states[id].outputs.len() {
                self.charge()?;
                let out = self.states[id].outputs[index];
                let state = &mut self.states[out];
                if state.cut {
                    continue;
                }
                let changed = match clock {
                    Some(clock) => state.clocks.insert(clock),
                    None => !std::mem::replace(&mut state.unknown, true),
                };
                if changed {
                    queue.push_back((out, clock));
                }
            }
        }
        Ok(())
    }

    fn crossings(&mut self, roots: &[usize]) -> Result<Vec<Crossing>> {
        let mut records = Vec::new();
        for channel in &self.graph.channels {
            self.charge()?;
            let destination = roots[channel.clock];
            let source = &self.states[channel.from];
            let launches = source
                .clocks
                .iter()
                .copied()
                .map(Some)
                .chain((source.unknown || source.clocks.is_empty()).then_some(None));
            for clock in launches.filter(|clock| *clock != Some(destination)) {
                check(self.token)?;
                if records.len() >= 65_536 {
                    return Err(HardwareError::LimitExceeded("CDC edge count"));
                }
                records.push(Crossing {
                    from: self.graph.name(channel.from).to_owned(),
                    to: self.graph.name(channel.to).to_owned(),
                    source_clock: clock.map(|id| self.graph.name(id).to_owned()),
                    destination_clock: self.graph.name(destination).to_owned(),
                    kind: channel.kind,
                    evidence: channel.evidence,
                    source: self.graph.sites[channel.site].source.clone(),
                });
            }
        }
        // A contract describes a complete channel. A sample describes the
        // actual data-to-storage edge and makes no claim of synchronization.
        for edge in &self.graph.edges {
            if !edge.is_data()
                || !matches!(
                    edge.kind,
                    EdgeKind::Register | EdgeKind::MemoryRead | EdgeKind::MemoryWrite
                )
            {
                continue;
            }
            self.charge()?;
            let (Some(from), Some(to)) = (edge.from, edge.to) else {
                continue;
            };
            let Some(destination) = self.graph.nodes[to.node].clock else {
                continue;
            };
            let Some(&source) = self.ids.get(&from) else {
                continue;
            };
            for &clock in &self.states[source].clocks {
                if clock != destination {
                    check(self.token)?;
                    if records.len() >= 65_536 {
                        return Err(HardwareError::LimitExceeded("CDC edge count"));
                    }
                    records.push(Crossing {
                        from: self.graph.name(from.node).to_owned(),
                        to: self.graph.name(to.node).to_owned(),
                        source_clock: Some(self.graph.name(clock).to_owned()),
                        destination_clock: self.graph.name(destination).to_owned(),
                        kind: CrossingKind::Sample,
                        evidence: CrossingEvidence::Connection,
                        source: self.graph.sites[edge.site].source.clone(),
                    });
                }
            }
        }
        records.sort_by(|a, b| {
            (
                &a.from,
                &a.to,
                &a.source_clock,
                &a.destination_clock,
                a.kind,
            )
                .cmp(&(
                    &b.from,
                    &b.to,
                    &b.source_clock,
                    &b.destination_clock,
                    b.kind,
                ))
        });
        records.dedup();
        Ok(records)
    }

    fn latencies(&mut self) -> Result<()> {
        let mut queue = VecDeque::new();
        let mut pending = Vec::new();
        for id in 0..self.states.len() {
            self.charge()?;
            let current = &self.states[id];
            let target = self.graph.nodes[current.value.node].clock;
            let crossing = current.clocks.len() > 1
                || target.is_some_and(|clock| {
                    current
                        .inputs
                        .iter()
                        .any(|&input| self.states[input].clocks.iter().any(|&c| c != clock))
                });
            pending.push(current.inputs.len());
            if crossing {
                self.states[id].latency = Some(Latency::unknown(Reason::ClockCrossing));
            }
            if self.states[id].latency.is_some() {
                queue.push_back(id);
            }
        }
        while let Some(id) = queue.pop_front() {
            for index in 0..self.states[id].outputs.len() {
                self.charge()?;
                let out = self.states[id].outputs[index];
                if self.states[out].latency.is_some() {
                    continue;
                }
                pending[out] -= 1;
                if pending[out] == 0 {
                    self.states[out].latency = Some(self.delay(out));
                    queue.push_back(out);
                }
            }
        }
        Ok(())
    }

    fn delay(&self, id: usize) -> Latency {
        let state = &self.states[id];
        let mut depth = None;
        let mut reason = None;
        for &input in &state.inputs {
            let latency = self.states[input].latency.expect("resolved predecessor");
            let problem = match (latency.cycles, latency.reason) {
                (Some(value), _) if depth.is_some_and(|d| d != value) => Some(Reason::MixedDepth),
                (Some(value), _) => {
                    depth = Some(value);
                    None
                }
                (_, Some(Reason::Constant)) => None,
                (_, reason) => reason,
            };
            if let Some(problem) = problem {
                reason = Some(reason.map_or(problem, |r: Reason| r.min(problem)));
            }
        }
        if let Some(reason) = reason {
            return Latency::unknown(reason);
        }
        let register = self.graph.nodes[state.value.node].clock.is_some();
        match depth {
            Some(value) => Latency::fixed(value + u32::from(register)),
            None => Latency::unknown(Reason::Constant),
        }
    }
}
