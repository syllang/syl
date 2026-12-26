//! Compose only combinational port dependencies, bottom up. Each summary keeps
//! one witness path per pair, so repeated instances don't expand the design.
use super::cdc::dependency_order;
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

fn constant(expr: &EirExpr) -> Option<u64> {
    match expr {
        EirExpr::Int(n) => Some(*n),
        EirExpr::Binary { op, left, right } => {
            let (a, b) = (constant(left)?, constant(right)?);
            match op {
                EirBinaryOp::Add => a.checked_add(b),
                EirBinaryOp::Sub => a.checked_sub(b),
                EirBinaryOp::Mul => a.checked_mul(b),
                _ => None,
            }
        }
        _ => None,
    }
}

#[derive(Default)]
struct Widths(BTreeMap<String, u64>);
impl Widths {
    fn collect(&mut self, items: &[EirItem]) {
        for item in items {
            match item {
                EirItem::Signal { name, width, .. } | EirItem::Storage { name, width, .. } => {
                    if let Some(w) = constant(width.expr()) {
                        self.0.insert(name.clone(), w);
                    }
                }
                EirItem::CellExpansion(c) => self.collect(c.items()),
                EirItem::SymbolicStaticFor { items, .. } => self.collect(items),
                EirItem::SymbolicStaticIf {
                    then_items,
                    else_items,
                    ..
                } => {
                    self.collect(then_items);
                    self.collect(else_items);
                }
                _ => {}
            }
        }
    }
    fn last(&self, expr: &EirExpr) -> Option<u64> {
        use EirExpr::*;
        match expr {
            Ident(name) => self.0.get(name)?.checked_sub(1),
            Slice { low, high, .. } => constant(high.expr())?.checked_sub(constant(low.expr())?),
            IndexedPartSelect { width, .. } => constant(width.expr())?.checked_sub(1),
            Unary { expr, .. } => self.last(expr),
            Binary {
                op: EirBinaryOp::Shr | EirBinaryOp::AShr | EirBinaryOp::Shl,
                left,
                ..
            } => self.last(left),
            Call { name, args } if name == "$resize" => constant(args.first()?)?.checked_sub(1),
            Call { name, args } if name == "$part_select" => constant(args.get(2)?)?.checked_sub(1),
            _ => None,
        }
    }
    // Keep the affine bit correspondence only through wiring and bitwise operators.
    // A dynamic selector reads the entire object and its index expression.
    fn reads(&self, expr: &EirExpr, range: Range, aligned: bool, out: &mut Vec<(Net, bool)>) {
        use EirExpr::*;
        match expr {
            Ident(name) => out.push((
                Net {
                    name: name.clone(),
                    range,
                },
                aligned,
            )),
            Slice { value, low, high } => {
                let part = constant(low.expr())
                    .zip(constant(high.expr()))
                    .and_then(|(l, h)| offset(range, l, h));
                self.reads(value, part, aligned && part.is_some(), out);
            }
            Index { value, index } | IndexedPartSelect { value, index, .. } => {
                let part = constant(index).and_then(|i| match expr {
                    IndexedPartSelect { width, .. } => match constant(width.expr()) {
                        Some(w) => {
                            let start = i.checked_mul(w)?;
                            offset(range, start, start.checked_add(w.checked_sub(1)?)?)
                        }
                        // For an unknown word width the array element index still
                        // distinguishes disjoint words of the same array.
                        None => Some((i, i)),
                    },
                    _ => Some((i, i)),
                });
                // A symbolic word number is not a bit offset. Preserve the word
                // identity, but never project it as bit zero onto an alias.
                let bit_offset =
                    !matches!(expr,IndexedPartSelect{width,..} if constant(width.expr()).is_none());
                self.reads(value, part, aligned && part.is_some() && bit_offset, out);
                self.reads(index, None, false, out);
            }
            Unary {
                op: EirUnaryOp::Not | EirUnaryOp::BitNot | EirUnaryOp::Signed | EirUnaryOp::Unsigned,
                expr,
            } => self.reads(expr, range, aligned, out),
            Unary { expr, .. } => self.reads(expr, None, false, out),
            Binary {
                op: op @ (EirBinaryOp::Shr | EirBinaryOp::AShr),
                left,
                right,
            } => {
                // Shift distances are independent data dependencies. A fixed
                // distance maps each surviving bit to a single source position.
                self.reads(right, None, false, out);
                if let (Some(distance), Some(last)) = (constant(right), self.last(left)) {
                    let (l, h) = range.unwrap_or((0, last));
                    let start = l.saturating_add(distance);
                    let end = h.saturating_add(distance);
                    if start <= last {
                        self.reads(left, Some((start, end.min(last))), aligned, out);
                    }
                    if *op == EirBinaryOp::AShr && end > last {
                        self.reads(left, Some((last, last)), false, out);
                    }
                } else {
                    self.reads(left, None, false, out);
                }
            }
            Call { name, args } if name == "$part_select" && args.len() == 3 => {
                let part = constant(&args[1])
                    .zip(constant(&args[2]))
                    .and_then(|(i, w)| offset(range, i, i.checked_add(w.checked_sub(1)?)?));
                self.reads(&args[0], part, aligned && part.is_some(), out);
                self.reads(&args[1], None, false, out);
            }
            Call { name, args } if name == "$resize" && args.len() == 2 => {
                // Truncation and zero extension only connect the shared low
                // bits. Sign extension also fans out the original sign bit.
                let source = &args[1];
                let signed = matches!(
                    source,
                    Unary {
                        op: EirUnaryOp::Signed,
                        ..
                    }
                );
                let requested = range.or_else(|| Some((0, self.last(expr)?)));
                match (requested, self.last(source)) {
                    (Some((lo, hi)), Some(last)) => {
                        if lo <= last {
                            self.reads(source, Some((lo, hi.min(last))), aligned, out);
                        }
                        if signed && hi > last {
                            self.reads(source, Some((last, last)), false, out);
                        }
                    }
                    _ if !signed => self.reads(source, requested, aligned, out),
                    _ => self.reads(source, None, false, out),
                }
            }
            Binary { op, left, right } => {
                let bitwise = matches!(
                    op,
                    EirBinaryOp::BitAnd | EirBinaryOp::BitOr | EirBinaryOp::BitXor
                );
                for part in [left, right] {
                    self.reads(
                        part,
                        if bitwise { range } else { None },
                        aligned && bitwise,
                        out,
                    );
                }
            }
            Mux {
                cond,
                then_value,
                else_value,
            } => {
                self.reads(cond, None, false, out);
                self.reads(then_value, range, aligned, out);
                self.reads(else_value, range, aligned, out);
            }
            Select { arms, default, .. } => {
                for arm in arms {
                    self.reads(arm.guard(), None, false, out);
                    self.reads(arm.value(), range, aligned, out);
                }
                self.reads(default, range, aligned, out);
            }
            Concat(parts) | Call { args: parts, .. } => {
                for part in parts {
                    self.reads(part, None, false, out)
                }
            }
            _ => {}
        }
    }
}
pub(super) fn read_names(expr: &EirExpr, out: &mut Vec<String>) {
    let mut nets = Vec::new();
    Widths::default().reads(expr, None, false, &mut nets);
    out.extend(nets.into_iter().map(|(n, _)| n.name));
}

type Conditions = BTreeMap<String, bool>;

fn require(conditions: &mut Conditions, key: String, level: bool) -> bool {
    match key.as_str() {
        "true" | "1" | "1'b1" => level,
        "false" | "0" | "1'b0" => !level,
        _ => *conditions.entry(key).or_insert(level) == level,
    }
}

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Relation {
    source: Net,
    target: Net,
    aligned: bool,
    conditions: Conditions,
}

fn low(range: Range) -> u64 {
    range.map_or(0, |r| r.0)
}

fn project(part: Range, base: Range, destination: Range) -> Range {
    let Some((l, h)) = part else {
        return destination;
    };
    let shift = |bit: u64| bit.checked_sub(low(base))?.checked_add(low(destination));
    Some((shift(l)?, shift(h)?))
}

impl Relation {
    fn then(&self, next: &Self) -> Option<Self> {
        if !self.target.overlaps(&next.source) {
            return None;
        }
        let mut conditions = self.conditions.clone();
        for (key, level) in &next.conditions {
            if !require(&mut conditions, key.clone(), *level) {
                return None;
            }
        }
        let join = match (self.target.range, next.source.range) {
            (Some((l, h)), Some((a, b))) => Some((l.max(a), h.min(b))),
            (a, b) => a.or(b),
        };
        let mut source = self.source.clone();
        let mut target = next.target.clone();
        if self.aligned {
            source.range = project(join, self.target.range, source.range);
        }
        if next.aligned {
            target.range = project(join, next.source.range, target.range);
        }
        Some(Self {
            source,
            target,
            aligned: self.aligned && next.aligned,
            conditions,
        })
    }
    fn closes(&self) -> bool {
        self.source.overlaps(&self.target)
            && (!self.aligned || low(self.source.range) == low(self.target.range))
    }
}

struct Edge {
    relation: Relation,
    via: Vec<String>,
    span: Span,
}
type Summary = BTreeMap<Relation, Vec<String>>;

fn edges(
    widths: &Widths,
    items: &[EirItem],
    guards: &Conditions,
    summaries: &BTreeMap<String, Summary>,
    out: &mut Vec<Edge>,
) {
    for item in items {
        match item {
            EirItem::CellExpansion(cell) => edges(widths, cell.items(), guards, summaries, out),
            EirItem::SymbolicStaticFor { items, .. } => {
                edges(widths, items, guards, summaries, out)
            }
            EirItem::SymbolicStaticIf {
                cond,
                then_items,
                else_items,
                ..
            } => {
                let (cond, positive) = match cond {
                    EirExpr::Unary {
                        op: EirUnaryOp::Not | EirUnaryOp::BitNot,
                        expr,
                    } => (expr.as_ref(), false),
                    _ => (cond, true),
                };
                for (arm, state) in [(then_items, positive), (else_items, !positive)] {
                    let mut guard = guards.clone();
                    if require(&mut guard, cond.fact_key(), state) {
                        edges(widths, arm, &guard, summaries, out);
                    }
                }
            }
            EirItem::Drive {
                lhs, rhs, origin, ..
            } => {
                let mut nets = Vec::new();
                widths.reads(&lhs.to_expr(), None, true, &mut nets);
                if nets.is_empty() {
                    continue;
                }
                let (target, aligned) = nets.remove(0);
                widths.reads(rhs, None, aligned, &mut nets);
                for (source, aligned) in nets {
                    out.push(Edge {
                        relation: Relation {
                            source,
                            target: target.clone(),
                            aligned,
                            conditions: guards.clone(),
                        },
                        via: Vec::new(),
                        span: origin.span(),
                    });
                }
            }
            EirItem::Instance(i) => {
                let Some(child) = summaries.get(i.module()) else {
                    continue;
                };
                let actual = |p: &Net| {
                    i.connections()
                        .iter()
                        .find(|c| c.formal() == p.name)
                        .map(|c| c.actual())
                };
                for (link, path) in child {
                    let (Some(value), Some(place)) = (actual(&link.source), actual(&link.target))
                    else {
                        continue;
                    };
                    let mut conditions = guards.clone();
                    let active = link.conditions.iter().all(|(k, b)| {
                        let key = i
                            .params()
                            .iter()
                            .find(|p| p.name() == k)
                            .map(|p| p.value().to_string())
                            .unwrap_or_else(|| format!("{}.{k}", i.name()));
                        require(&mut conditions, key, *b)
                    });
                    if !active {
                        continue;
                    }
                    let mut nets = Vec::new();
                    widths.reads(place, link.target.range, true, &mut nets);
                    if nets.is_empty() {
                        continue;
                    }
                    let (target, aligned) = nets.remove(0);
                    widths.reads(value, link.source.range, aligned && link.aligned, &mut nets);
                    for (source, aligned) in nets {
                        out.push(Edge {
                            relation: Relation {
                                source,
                                target: target.clone(),
                                aligned,
                                conditions: conditions.clone(),
                            },
                            via: path
                                .iter()
                                .map(|p| format!("{}.{p}", i.source_name()))
                                .collect(),
                            span: i.origin().span(),
                        });
                    }
                }
            }
            _ => {}
        }
    }
}

// Topological pruning first removes every node outside a potential cycle.
// Refine the remaining walks by range and guard before reporting a loop.
fn residual(edges: &[Edge], outgoing: &BTreeMap<&str, Vec<usize>>) -> BTreeSet<String> {
    let mut incoming = BTreeMap::<String, usize>::new();
    for e in edges {
        incoming.entry(e.relation.source.name.clone()).or_default();
        *incoming.entry(e.relation.target.name.clone()).or_default() += 1;
    }
    let mut queue: VecDeque<_> = incoming
        .iter()
        .filter(|(_, n)| **n == 0)
        .map(|(name, _)| name.clone())
        .collect();
    while let Some(name) = queue.pop_front() {
        incoming.remove(&name);
        for &id in outgoing.get(name.as_str()).into_iter().flatten() {
            let target = &edges[id].relation.target.name;
            let n = incoming.get_mut(target).unwrap();
            *n -= 1;
            if *n == 0 {
                queue.push_back(target.clone());
            }
        }
    }
    incoming.into_keys().collect()
}

fn analyze(
    module: &EirModule,
    summaries: &BTreeMap<String, Summary>,
) -> Result<Summary, CompileError> {
    let inputs = module
        .ports()
        .iter()
        .filter(|p| p.direction() != EirDirection::Out)
        .map(|p| p.name())
        .collect::<BTreeSet<_>>();
    let outputs = module
        .ports()
        .iter()
        .filter(|p| p.direction() != EirDirection::In)
        .map(|p| p.name())
        .collect::<BTreeSet<_>>();
    let mut summary = Summary::new();
    if module.is_extern() {
        if !module
            .ports()
            .iter()
            .any(|p| matches!(p.domain(), EirPortDomain::Clock { .. }))
        {
            for a in &inputs {
                for b in &outputs {
                    // An external bidirectional pad is not its own driver.
                    if a == b {
                        continue;
                    }
                    summary.insert(
                        Relation {
                            source: Net::whole(a),
                            target: Net::whole(b),
                            aligned: false,
                            conditions: Conditions::new(),
                        },
                        vec![a.to_string(), b.to_string()],
                    );
                }
            }
        }
        return Ok(summary);
    }
    let mut links = Vec::new();
    let mut widths = Widths::default();
    for port in module.ports() {
        if let Some(w) = constant(port.width_bound().expr()) {
            widths.0.insert(port.name().into(), w);
        }
    }
    widths.collect(module.items());
    edges(
        &widths,
        module.items(),
        &Conditions::new(),
        summaries,
        &mut links,
    );
    let mut outgoing = BTreeMap::<&str, Vec<usize>>::new();
    for (id, edge) in links.iter().enumerate() {
        outgoing
            .entry(&edge.relation.source.name)
            .or_default()
            .push(id);
    }
    let candidates = residual(&links, &outgoing);
    let mut paths = VecDeque::new();
    for edge in &links {
        let r = &edge.relation;
        if !inputs.contains(r.source.name.as_str()) && !candidates.contains(&r.source.name) {
            continue;
        }
        let mut path = vec![r.source.label()];
        path.extend(edge.via.iter().cloned());
        path.push(r.target.label());
        paths.push_back((r.clone(), path, edge.span));
    }
    let mut seen = BTreeSet::new();
    while let Some((r, mut path, span)) = paths.pop_front() {
        if r.closes() {
            return Err(CompileError::driver_error(
                DriverError::CombinationalCycle {
                    module: module.name().into(),
                    chain: path.join(" -> "),
                },
                span,
            ));
        }
        if !seen.insert(r.clone()) {
            continue;
        }
        if inputs.contains(r.source.name.as_str()) && outputs.contains(r.target.name.as_str()) {
            summary.insert(r.clone(), path.clone());
        }
        for &id in outgoing.get(r.target.name.as_str()).into_iter().flatten() {
            let edge = &links[id];
            if let Some(composed) = r.then(&edge.relation) {
                let len = path.len();
                path.extend(edge.via.iter().cloned());
                path.push(composed.target.label());
                paths.push_back((composed, path.clone(), span));
                path.truncate(len);
            }
        }
    }
    Ok(summary)
}

pub(super) fn collect_errors(design: &EirDesign) -> Vec<CompileError> {
    let mut errors = Vec::new();
    let mut summaries = BTreeMap::new();
    for module in dependency_order(design) {
        match analyze(module, &summaries) {
            Ok(summary) => {
                summaries.insert(module.name().to_string(), summary);
            }
            Err(error) => errors.push(error),
        }
    }
    errors
}
