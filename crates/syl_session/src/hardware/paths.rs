use super::{
    CombinationalPath, Direction, EdgeKind, InspectOptions, PathStop, Result, SignalKind, check,
    graph::{Endpoint, Graph},
};
use crate::CancellationToken;
use std::collections::BTreeSet;

type Walk = (Vec<Endpoint>, PathStop);

pub(super) fn enumerate(
    graph: &Graph,
    id: usize,
    options: &InspectOptions,
    token: &CancellationToken,
) -> Result<(Vec<CombinationalPath>, bool)> {
    let mut truncated = false;
    let mut traces = [Vec::new(), Vec::new()];
    let directions = [Direction::Upstream, Direction::Downstream];
    for (direction, paths) in directions.into_iter().zip(&mut traces) {
        let mut walk = Walker {
            graph,
            direction,
            options,
            token,
            paths,
            seen: BTreeSet::new(),
            truncated: false,
        };
        walk.run(graph.whole(id))?;
        truncated |= walk.truncated;
    }
    truncated |= traces[0].len() + traces[1].len() > options.max_paths;
    // Interleave the directions so a large fan-in cannot hide the fan-out.
    let mut paths = Vec::new();
    let mut steps = 0;
    for index in 0..traces[0].len().max(traces[1].len()) {
        for (direction, trace) in directions.into_iter().zip(&traces) {
            check(token)?;
            if paths.len() == options.max_paths {
                return Ok((paths, truncated));
            }
            let Some((walk, stop)) = trace.get(index) else {
                continue;
            };
            steps += walk.len();
            if steps > 32_768 {
                return Ok((paths, true));
            }
            paths.push(CombinationalPath {
                direction,
                signals: walk.iter().map(|p| graph.name(p.node).to_owned()).collect(),
                locations: walk
                    .iter()
                    .map(|p| graph.nodes[p.node].signal.source.clone())
                    .collect(),
                bits: walk.iter().map(|p| p.bits).collect(),
                stop: *stop,
            });
        }
    }
    Ok((paths, truncated))
}

struct Frame {
    value: Endpoint,
    next: usize,
    followed: bool,
    stop: Option<PathStop>,
}

impl Frame {
    fn new(value: Endpoint, stop: Option<PathStop>) -> Self {
        Self {
            value,
            next: 0,
            followed: false,
            stop,
        }
    }
}

struct Walker<'a> {
    graph: &'a Graph,
    direction: Direction,
    options: &'a InspectOptions,
    token: &'a CancellationToken,
    paths: &'a mut Vec<Walk>,
    seen: BTreeSet<Walk>,
    truncated: bool,
}

impl Walker<'_> {
    fn run(&mut self, root: Endpoint) -> Result<()> {
        let mut stack = vec![Frame::new(root, None)];
        // A chain of diamonds may have exponentially many walks with identical
        // endpoints. Limit traversal separately from emitted, deduplicated paths.
        let mut remaining = 65_536;
        while !stack.is_empty() {
            check(self.token)?;
            if remaining == 0 || self.paths.len() > self.options.max_paths {
                self.truncated = true;
                break;
            }
            remaining -= 1;
            let last = stack.len() - 1;
            let frame = &mut stack[last];
            let value = frame.value;
            if let Some(stop) = frame.stop.or_else(|| self.boundary(value)) {
                self.record(&stack, stop);
                stack.pop();
                continue;
            }
            let adjacent = self.graph.incident(value.node, self.direction);
            let Some(&index) = adjacent.get(frame.next) else {
                if !frame.followed {
                    self.record(
                        &stack,
                        match self.direction {
                            Direction::Upstream => PathStop::Undriven,
                            Direction::Downstream => PathStop::Unused,
                        },
                    );
                }
                stack.pop();
                continue;
            };
            frame.next += 1;
            let edge = &self.graph.edges[index];
            if !edge.is_data() && !matches!(edge.kind, EdgeKind::Assertion | EdgeKind::Log) {
                continue;
            }
            let Some(peer) = edge.follow(value.bits, self.direction) else {
                continue;
            };
            frame.followed = true;
            let stop = match edge.kind {
                EdgeKind::Register => Some(PathStop::Sequential),
                EdgeKind::MemoryRead | EdgeKind::MemoryWrite => Some(PathStop::Memory),
                EdgeKind::Extern => Some(PathStop::Opaque),
                EdgeKind::Inout => Some(PathStop::Bidirectional),
                EdgeKind::Assertion | EdgeKind::Log => Some(PathStop::Observation),
                _ => None,
            };
            let Some(peer) = peer else {
                self.record(&stack, stop.unwrap_or(PathStop::Constant));
                continue;
            };
            if last >= self.options.max_depth {
                self.record(&stack, PathStop::DepthLimit);
                self.truncated = true;
                stack.pop();
                continue;
            }
            let stop = stop.or_else(|| {
                stack
                    .iter()
                    .any(|f| f.value == peer)
                    .then_some(PathStop::Cycle)
            });
            stack.push(Frame::new(peer, stop));
        }
        Ok(())
    }

    fn boundary(&self, endpoint: Endpoint) -> Option<PathStop> {
        let node = &self.graph.nodes[endpoint.node];
        let upstream = self.direction == Direction::Upstream;
        match node.signal.kind {
            SignalKind::Inout => Some(PathStop::Bidirectional),
            SignalKind::Input if node.top_port && upstream => Some(PathStop::Input),
            SignalKind::Output if node.top_port && !upstream => Some(PathStop::Output),
            SignalKind::Output if node.external && upstream => Some(PathStop::Opaque),
            _ if upstream
                && node
                    .incoming
                    .iter()
                    .any(|&edge| self.graph.edges[edge].kind == EdgeKind::MemoryRead) =>
            {
                Some(PathStop::Memory)
            }
            SignalKind::Register if upstream => Some(PathStop::Sequential),
            SignalKind::Memory if upstream => Some(PathStop::Memory),
            _ => None,
        }
    }

    fn record(&mut self, stack: &[Frame], stop: PathStop) {
        let walk = (stack.iter().map(|f| f.value).collect(), stop);
        if self.seen.insert(walk.clone()) {
            self.paths.push(walk);
        }
    }
}
