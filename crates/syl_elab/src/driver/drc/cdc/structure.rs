//! Prove an annotation against the implemented path before removing any sample
//! from the summary. The minimum number of destination flops covers bypasses
//! even when a second (longer) path also reaches the output.
mod hierarchy;
mod reset;
use super::{Flow, Sample, canonical_clock, expression_flow, place_root};
use crate::{
    CompileError, DriverError,
    eir::{EirDesign, EirDirection, EirExpr, EirItem, EirModule},
};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use syl_sema::SummaryCdcCrossing;

#[derive(Default)]
pub(super) struct Protection {
    pub first_stages: BTreeSet<(String, String, String)>,
    pub ram_reads: BTreeSet<String>,
}

#[derive(Default)]
struct Graph {
    forward: BTreeMap<String, Vec<(String, usize)>>,
    backward: BTreeMap<String, Vec<(String, usize)>>,
}

impl Graph {
    fn add(&mut self, sources: &[EirExpr], target: &str, weight: usize) {
        for source in sources {
            self.read("", source, target, weight);
        }
    }
    fn read(&mut self, prefix: &str, source: &EirExpr, target: &str, weight: usize) {
        let mut names = Vec::new();
        super::super::comb::read_names(source, &mut names);
        for name in names {
            self.connect(format!("{prefix}{name}"), target, weight);
        }
    }
    fn connect(&mut self, source: String, target: &str, weight: usize) {
        self.forward
            .entry(source.clone())
            .or_default()
            .push((target.into(), weight));
        self.backward
            .entry(target.into())
            .or_default()
            .push((source, weight));
    }
}

fn distances(
    edges: &BTreeMap<String, Vec<(String, usize)>>,
    start: &str,
) -> BTreeMap<String, usize> {
    let mut result = BTreeMap::from([(start.to_owned(), 0)]);
    let mut queue = VecDeque::from([start.to_owned()]);
    while let Some(name) = queue.pop_front() {
        for (next, weight) in edges.get(&name).into_iter().flatten() {
            let distance = result[&name] + weight;
            if result.get(next).is_none_or(|&d| d > distance) {
                result.insert(next.clone(), distance);
                if *weight == 0 {
                    queue.push_front(next.clone())
                } else {
                    queue.push_back(next.clone())
                }
            }
        }
    }
    result
}

pub(super) struct Implementation<'a> {
    pub design: &'a EirDesign,
    pub module: &'a EirModule,
    pub crossings: &'a [SummaryCdcCrossing],
    pub aliases: &'a BTreeMap<String, String>,
    pub edges: &'a [(String, Vec<EirExpr>)],
    pub flows: &'a BTreeMap<String, Flow>,
    pub samples: &'a [Sample],
}

impl Implementation<'_> {
    pub fn verify(
        &self,
        crossing: &SummaryCdcCrossing,
        protected: &mut Protection,
    ) -> Result<(), CompileError> {
        let src = crossing.input_port();
        let dst = crossing.output_port();
        let clock = canonical_clock(crossing.dst_clock(), self.aliases);
        let error = |reason: String| {
            CompileError::driver_error(
                DriverError::InvalidSynchronizer {
                    src: src.into(),
                    dst: dst.into(),
                    clock: clock.clone(),
                    reason,
                },
                self.module.origin().map(|o| o.span()).unwrap_or_default(),
            )
        };
        let mut graph = Graph::default();
        for (target, reads) in self.edges {
            graph.add(reads, target, 0);
        }
        let from_src = |e: &EirExpr| {
            expression_flow(std::slice::from_ref(e), self.flows)
                .inputs
                .contains(src)
        };
        let mut items = Vec::new();
        super::flatten(self.module.items(), &mut items);
        let release = reset::release_chain(self.module, &items, self.aliases, crossing, &clock);
        let crossed_reset = reset::crosses_domain(self.module, src, &clock);
        let mut registers = BTreeSet::new();
        let mut writes = BTreeSet::new();
        let mut sync_reads = Vec::new();
        for item in items {
            match item {
                EirItem::Instance(instance) => {
                    graph.expand(
                        self.design,
                        instance,
                        hierarchy::Frame {
                            prefix: "",
                            aliases: self.aliases,
                            clocks: &BTreeSet::from([clock.clone()]),
                        },
                        &mut BTreeSet::new(),
                    );
                }
                EirItem::ClockedStorage {
                    clock: clk,
                    target,
                    next,
                    reset,
                    ..
                } => {
                    let Some(root) = place_root(&target.to_expr()).map(str::to_owned) else {
                        continue;
                    };
                    let dest = canonical_clock(&clk.fact_key(), self.aliases) == clock;
                    graph.add(std::slice::from_ref(next), &root, usize::from(dest));
                    if let Some(reset) = reset {
                        // Asynchronous assertion is intentional only on the verified
                        // reset chain. Its release enters at the first stage.
                        if release.first() == Some(&root) {
                            graph.connect(src.into(), &root, 1);
                        } else if !release.contains(&root) {
                            if crossed_reset
                                && dest
                                && canonical_clock(&reset.condition().fact_key(), self.aliases)
                                    == src
                            {
                                return Err(error(format!(
                                    "asynchronous reset of {root} is outside the synchronized release chain"
                                )));
                            }
                            graph.add(
                                &[reset.condition().clone(), reset.value().clone()],
                                &root,
                                0,
                            );
                        }
                    }
                    if dest {
                        registers.insert(root);
                    }
                }
                EirItem::MemoryWrite {
                    memory,
                    enable,
                    addr,
                    data,
                    mask,
                    ..
                } => {
                    if let Some((bits, ..)) = mask {
                        graph.read("", bits, memory, 0);
                    }
                    if from_src(data)
                        && !from_src(enable)
                        && !from_src(addr)
                        && !mask.as_ref().is_some_and(|(bits, ..)| from_src(bits))
                    {
                        writes.insert(memory.as_str());
                    }
                    graph.add(&[enable.clone(), addr.clone(), data.clone()], memory, 0);
                }
                EirItem::MemorySyncRead {
                    target,
                    clock: clk,
                    memory,
                    enable,
                    addr,
                    ..
                } => {
                    let Some(root) = place_root(&target.to_expr()).map(str::to_owned) else {
                        continue;
                    };
                    graph.add(&[enable.clone(), addr.clone()], &root, 0);
                    sync_reads.push((memory, root, canonical_clock(&clk.fact_key(), self.aliases)));
                }
                _ => {}
            }
        }
        let mut ram = None;
        for (memory, target, clk) in sync_reads {
            if clk == clock
                && writes.contains(memory.as_str())
                && super::combinationally_reaches(&target, dst, self.edges)
            {
                ram = Some((target, memory));
            } else {
                graph.add(&[EirExpr::ident(memory)], &target, 0);
            }
        }
        let depth = distances(&graph.forward, src);
        for port in self
            .module
            .ports()
            .iter()
            .filter(|p| p.direction() != EirDirection::In)
        {
            // A separately declared sink is checked against its own clock.
            if port.name() != dst
                && self
                    .crossings
                    .iter()
                    .any(|c| c.input_port() == src && c.output_port() == port.name())
            {
                continue;
            }
            if let Some(&stages) = depth.get(port.name())
                && stages < 2
            {
                return Err(error(format!(
                    "{} reaches {} through {stages} destination registers, at least 2 required",
                    src,
                    port.name()
                )));
            }
        }
        if let Some((target, memory)) = ram {
            if self.samples.iter().any(|s| {
                s.target != *memory && expression_flow(&s.reads, self.flows).inputs.contains(src)
            }) || depth.contains_key(dst)
                || writes.len() != 1
            {
                return Err(error(
                    "RAM crossing input must feed only the write data port".into(),
                ));
            }
            protected.ram_reads.insert(target);
        } else if depth.contains_key(dst) {
            let upstream = distances(&graph.backward, dst);
            for target in release {
                protected
                    .first_stages
                    .insert((src.into(), target, clock.clone()));
            }
            // A child summary names its input as the sample point. Only
            // protect the specific instance input on the proven path.
            for sample in self.samples {
                if sample.clock == clock
                    && sample.target.contains('.')
                    && upstream.contains_key(&sample.target)
                    && depth.get(&sample.target) == Some(&0)
                {
                    protected.first_stages.insert((
                        src.into(),
                        sample.target.clone(),
                        clock.clone(),
                    ));
                }
            }
            for target in registers {
                if upstream.contains_key(&target) && depth.get(&target) == Some(&1) {
                    protected
                        .first_stages
                        .insert((src.into(), target, clock.clone()));
                }
            }
        } else {
            return Err(error(
                "no path through two destination registers or a synchronous RAM read".into(),
            ));
        }
        Ok(())
    }
}
