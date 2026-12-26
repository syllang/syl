//! Compose only combinational port dependencies, bottom up. Each summary keeps
//! one witness path per pair, so repeated instances don't expand the design.
use super::cdc::{dependency_order, flatten};
use crate::{
    CompileError, DriverError,
    eir::{
        EirBinaryOp, EirDesign, EirDirection, EirExpr, EirItem, EirModule, EirPortDomain,
        EirUnaryOp,
    },
};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use syl_span::Span;

type Range = Option<(u64, u64)>;
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Net {
    name: String,
    range: Range,
}
impl Net {
    fn whole(name: &str) -> Self {
        Self {
            name: name.into(),
            range: None,
        }
    }
    fn overlaps(&self, other: &Self) -> bool {
        self.name == other.name
            && match (self.range, other.range) {
                (Some((a, b)), Some((c, d))) => a <= d && c <= b,
                _ => true,
            }
    }
    fn label(&self) -> String {
        match self.range {
            Some((l, h)) if l == h => format!("{}[{l}]", self.name),
            Some((l, h)) => format!("{}[{h}:{l}]", self.name),
            None => self.name.clone(),
        }
    }
}

fn offset(range: Range, start: u64, end: u64) -> Range {
    match range {
        Some((lo, hi)) => Some((start.checked_add(lo)?, start.checked_add(hi)?)),
        None => Some((start, end)),
    }
}

// Project static selectors through wires and bitwise expressions. A dynamic
// index depends on both the index and the whole selected object.
fn reads(expr: &EirExpr, range: Range, out: &mut Vec<Net>) {
    use EirExpr::*;
    match expr {
        Ident(name) => out.push(Net {
            name: name.clone(),
            range,
        }),
        Slice { value, low, high } => {
            let part = match (low.expr(), high.expr()) {
                (Int(lo), Int(hi)) => offset(range, *lo, *hi),
                _ => None,
            };
            reads(value, part, out);
        }
        Index { value, index } | IndexedPartSelect { value, index, .. } => {
            let part = if let Int(lo) = index.as_ref() {
                match expr {
                    IndexedPartSelect { width, .. } => match width.expr() {
                        Int(w) => lo.checked_mul(*w).and_then(|start| {
                            offset(range, start, start.checked_add(w.checked_sub(1)?)?)
                        }),
                        _ => None,
                    },
                    _ => Some((*lo, *lo)),
                }
            } else {
                None
            };
            reads(value, part, out);
            reads(index, None, out);
        }
        Unary { op, expr } => reads(expr, if *op == EirUnaryOp::Not { range } else { None }, out),
        Binary { op, left, right } => {
            let r = if matches!(
                op,
                EirBinaryOp::BitAnd | EirBinaryOp::BitOr | EirBinaryOp::BitXor
            ) {
                range
            } else {
                None
            };
            reads(left, r, out);
            reads(right, r, out);
        }
        Mux {
            cond,
            then_value,
            else_value,
        } => {
            reads(cond, None, out);
            reads(then_value, range, out);
            reads(else_value, range, out);
        }
        Select { arms, default, .. } => {
            for arm in arms {
                reads(arm.guard(), None, out);
                reads(arm.value(), range, out);
            }
            reads(default, range, out);
        }
        Concat(parts) | Call { args: parts, .. } => {
            for part in parts {
                reads(part, None, out);
            }
        }
        _ => {}
    }
}

struct Drive {
    target: Net,
    sources: Vec<Net>,
    via: Vec<String>,
    span: Span,
}
type Summary = BTreeMap<(Net, Net), Vec<String>>;

fn drives(module: &EirModule, summaries: &BTreeMap<String, Summary>) -> Vec<Drive> {
    let mut items = Vec::new();
    flatten(module.items(), &mut items);
    let mut drives = Vec::new();
    for item in items {
        match item {
            EirItem::Drive {
                lhs, rhs, origin, ..
            } => {
                let mut nets = Vec::new();
                reads(&lhs.to_expr(), None, &mut nets);
                if nets.is_empty() {
                    continue;
                }
                let target = nets.remove(0);
                reads(rhs, None, &mut nets);
                drives.push(Drive {
                    target,
                    sources: nets,
                    via: Vec::new(),
                    span: origin.span(),
                });
            }
            EirItem::Instance(instance) => {
                let Some(child) = summaries.get(instance.module()) else {
                    continue;
                };
                let actual = |port: &Net| {
                    instance
                        .connections()
                        .iter()
                        .find(|c| c.formal() == port.name)
                        .map(|c| c.actual())
                };
                for ((input, output), path) in child {
                    let (Some(value), Some(place)) = (actual(input), actual(output)) else {
                        continue;
                    };
                    let mut nets = Vec::new();
                    reads(place, output.range, &mut nets);
                    if nets.is_empty() {
                        continue;
                    }
                    let target = nets.remove(0);
                    reads(value, input.range, &mut nets);
                    let via = path
                        .iter()
                        .map(|p| format!("{}.{p}", instance.source_name()))
                        .collect();
                    drives.push(Drive {
                        target,
                        sources: nets,
                        via,
                        span: instance.origin().span(),
                    });
                }
            }
            // Neither clocked storage nor a memory write or synchronous read
            // can propagate a combinational dependency.
            _ => {}
        }
    }
    drives
}

pub(super) fn collect_errors(design: &EirDesign) -> Vec<CompileError> {
    let mut errors = Vec::new();
    let mut summaries = BTreeMap::new();
    for module in dependency_order(design) {
        let mut summary = Summary::new();
        let inputs = module
            .ports()
            .iter()
            .filter(|p| p.direction() == EirDirection::In)
            .map(|p| p.name())
            .collect::<BTreeSet<_>>();
        let outputs = module
            .ports()
            .iter()
            .filter(|p| p.direction() == EirDirection::Out)
            .map(|p| p.name())
            .collect::<BTreeSet<_>>();
        if module.is_extern() {
            if !module
                .ports()
                .iter()
                .any(|p| matches!(p.domain(), EirPortDomain::Clock { .. }))
            {
                for input in &inputs {
                    for output in &outputs {
                        summary.insert(
                            (Net::whole(input), Net::whole(output)),
                            vec![input.to_string(), output.to_string()],
                        );
                    }
                }
            }
        } else {
            let drivers = drives(module, &summaries);
            let mut writers = BTreeMap::<_, Vec<usize>>::new();
            for (id, drive) in drivers.iter().enumerate() {
                writers.entry(&drive.target.name).or_default().push(id);
            }
            let mut incoming = vec![BTreeSet::new(); drivers.len()];
            let mut outgoing = vec![Vec::new(); drivers.len()];
            let mut paths = vec![BTreeMap::<Net, Vec<String>>::new(); drivers.len()];
            let mut ready = VecDeque::new();
            for (id, d) in drivers.iter().enumerate() {
                for source in &d.sources {
                    if inputs.contains(source.name.as_str()) {
                        paths[id].insert(source.clone(), vec![source.label()]);
                    }
                    for &writer in writers.get(&source.name).into_iter().flatten() {
                        if drivers[writer].target.overlaps(source) && incoming[id].insert(writer) {
                            outgoing[writer].push(id);
                        }
                    }
                }
                if incoming[id].is_empty() {
                    ready.push_back(id);
                }
            }
            while let Some(id) = ready.pop_front() {
                let d = &drivers[id];
                for (input, mut path) in std::mem::take(&mut paths[id]) {
                    path.extend(d.via.iter().cloned());
                    path.push(d.target.label());
                    if outputs.contains(d.target.name.as_str()) {
                        summary.insert((input.clone(), d.target.clone()), path.clone());
                    }
                    for &next in &outgoing[id] {
                        paths[next]
                            .entry(input.clone())
                            .or_insert_with(|| path.clone());
                    }
                }
                for &next in &outgoing[id] {
                    incoming[next].remove(&id);
                    if incoming[next].is_empty() {
                        ready.push_back(next);
                    }
                }
            }
            // Every remaining node has a predecessor. Walking backwards until
            // the first repeated node isolates a cycle without recursive DFS.
            if let Some(mut id) = incoming.iter().position(|s| !s.is_empty()) {
                let mut visited = BTreeMap::new();
                let mut chain = Vec::new();
                let start = loop {
                    if let Some(start) = visited.insert(id, chain.len()) {
                        break start;
                    }
                    chain.push(id);
                    id = *incoming[id].first().unwrap();
                };
                let mut path = vec![drivers[id].target.label()];
                for &node in chain[start..].iter().rev() {
                    path.extend(drivers[node].via.iter().cloned());
                    path.push(drivers[node].target.label());
                }
                errors.push(CompileError::driver_error(
                    DriverError::CombinationalCycle {
                        module: module.name().into(),
                        chain: path.join(" -> "),
                    },
                    drivers[id].span,
                ));
            }
        }
        summaries.insert(module.name().to_string(), summary);
    }
    errors
}

pub(super) fn read_names(expr: &EirExpr, out: &mut Vec<String>) {
    let mut nets = Vec::new();
    reads(expr, None, &mut nets);
    out.extend(nets.into_iter().map(|n| n.name));
}
