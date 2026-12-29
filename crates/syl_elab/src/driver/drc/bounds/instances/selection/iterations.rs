//! Use a representative of each interval between static comparisons.
//! Use direct offsets first, then split monotone comparisons by their
//! exact transitions. Other dependencies may require individual visits.
mod forward;
mod partition;
use crate::driver::drc::bounds::instances::Projection;
use forward::Forward;

use crate::{
    driver::place::DriverExpr,
    eir::{EirBinaryOp as Op, EirExpr, EirItem, EirModule, EirUnaryOp},
    specialization::{Bindings, ParamValue, number},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Range,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Offsets {
    Disabled,
    Enabled,
    Used,
}

// One budget for all extra replica visits in each traversal, including
// nested loops. Keep ordinary wiring independent of the trip count.
pub(in crate::driver::drc::bounds::instances) struct Budget<'a> {
    remaining: usize,
    limited: bool,
    offsets: Offsets,
    modules: &'a BTreeMap<&'a str, &'a EirModule>,
    projections: &'a BTreeMap<&'a str, Vec<Projection<'a>>>,
    forward_work: usize,
}

impl<'a> Budget<'a> {
    pub(in crate::driver::drc::bounds::instances) fn new(
        modules: &'a BTreeMap<&'a str, &'a EirModule>,
        projections: &'a BTreeMap<&'a str, Vec<Projection<'a>>>,
    ) -> Self {
        Self {
            remaining: 10_000,
            limited: false,
            offsets: Offsets::Enabled,
            modules,
            projections,
            forward_work: 10_000,
        }
    }

    // Extra cut points can exhaust the shared budget, or leave enough
    // room for an earlier loop to expand at the expense of a later one.
    // Keep an independent allowance for direct comparisons in either case.
    pub(in crate::driver::drc::bounds::instances) fn direct_fallback(&self) -> Option<Self> {
        (self.limited && self.offsets == Offsets::Used).then(|| Self {
            offsets: Offsets::Disabled,
            ..Self::new(self.modules, self.projections)
        })
    }

    fn reserve(&mut self, extra: u64, cost: usize) -> bool {
        if extra > (self.remaining / cost) as u64 {
            self.limited = true;
            return false;
        }
        self.remaining -= extra as usize * cost;
        true
    }

    pub(super) fn iterations(
        &mut self,
        items: &[EirItem],
        index: &str,
        range: Range<u64>,
        bindings: &Bindings,
    ) -> Vec<Option<u64>> {
        let extra = range.end - range.start - 1;
        if extra == 0 {
            return vec![Some(range.start)];
        }
        let mut plan = Plan::new(index, bindings, self.offsets, range.clone());
        plan.cuts.insert(range.start);
        let simple = plan.scan(items) & self.follow(&mut plan, 0);
        self.offsets = plan.offsets;
        if !simple {
            if self.reserve(extra, plan.cost) {
                return range.map(Some).collect();
            }
            // Retain concrete witnesses at both ends and at recognized
            // guard boundaries. No inference is made for intervening values.
            plan.cuts.insert(range.end - 1);
        }
        plan.cuts.retain(|n| range.contains(n));
        if self.reserve((plan.cuts.len() - 1) as u64, plan.cost) {
            plan.cuts
                .into_iter()
                .map(Some)
                .chain((!simple).then_some(None))
                .collect()
        } else {
            // A nonempty body still exists even if the index is unknown.
            vec![None]
        }
    }
}

struct Plan<'a> {
    offsets: Offsets,
    index: &'a str,
    bindings: Bindings,
    refinements: u64,
    range: Range<u64>,
    cost: usize,
    cuts: BTreeSet<u64>,
    forwarded: Vec<Forward<'a>>,
    aliases: BTreeMap<String, u64>,
}

impl<'a> Plan<'a> {
    fn new(index: &'a str, bindings: &Bindings, offsets: Offsets, range: Range<u64>) -> Self {
        Self {
            offsets,
            index,
            bindings: bindings.clone(),
            refinements: 64,
            range,
            cost: 1 + bindings.len(),
            cuts: BTreeSet::new(),
            forwarded: vec![],
            aliases: BTreeMap::new(),
        }
    }

    fn mentions_index(&self, text: &str) -> bool {
        text.split(|c: char| !c.is_alphanumeric() && c != '_')
            .any(|word| word == self.index || self.aliases.contains_key(word))
    }

    fn scan(&mut self, items: &'a [EirItem]) -> bool {
        let original = self.aliases.clone();
        let mut simple = true;
        self.cost += items.len();
        for item in items {
            match item {
                EirItem::CellExpansion(e) => simple &= self.scan(e.items()),
                EirItem::StaticParam { name, value, .. } => {
                    if let Some(offset) = self.index_offset(value) {
                        self.aliases.insert(name.clone(), offset);
                    } else {
                        simple &= !self.mentions_index(&value.fact_key());
                    }
                }
                EirItem::Instance(i) => {
                    self.cost += i.params().len();
                    for bind in i.params() {
                        let offset = if bind.value() == self.index {
                            Some(0)
                        } else {
                            self.aliases.get(bind.value()).copied()
                        };
                        if let Some(offset) = offset {
                            self.forwarded.push(Forward {
                                instance: i,
                                parameter: bind.name(),
                                offset,
                                scope: self.bindings.clone(),
                            });
                        } else {
                            simple &= !self.mentions_index(bind.value());
                        }
                    }
                }
                EirItem::SymbolicStaticIf {
                    cond,
                    then_items,
                    else_items,
                    ..
                } => {
                    simple &= self.guard(cond);
                    simple &= self.scan(then_items);
                    simple &= self.scan(else_items);
                }
                EirItem::SymbolicStaticFor {
                    index,
                    start,
                    end,
                    items,
                    ..
                } => {
                    let start = start.fact_key();
                    let end = end.fact_key();
                    let range = number(&start, &self.bindings)
                        .ok()
                        .zip(number(&end, &self.bindings).ok());
                    simple &= !self.mentions_index(&start) && !self.mentions_index(&end);
                    simple &= self.nested(index, items, range);
                }
                _ => {}
            }
        }
        self.aliases = original;
        simple
    }

    // If an inner counter occurs on the other side of a comparison,
    // union the outer cuts for each inner value. Share a small allowance
    // across all nested loops, including unsuccessful refinements.
    fn nested(&mut self, index: &str, items: &'a [EirItem], limits: Option<(u64, u64)>) -> bool {
        if limits.is_some_and(|(start, end)| start >= end) {
            return true;
        }
        let edges = self.forwarded.len();
        if self.scan(items) {
            return true;
        }
        let Some((lo, hi)) = limits.filter(|(lo, hi)| hi - lo <= self.refinements) else {
            return false;
        };
        self.refinements -= hi - lo;
        self.forwarded.truncate(edges);
        let cost = self.cost;
        let mut exact = true;
        for value in lo..hi {
            self.bindings
                .insert(index.to_owned(), ParamValue::Nat(value));
            exact &= self.scan(items);
            // Refinement changes the cuts, not the number of operations
            // per visit of the enclosing replica.
            self.cost = cost;
        }
        self.bindings.remove(index);
        exact
    }

    fn index_offset(&self, expr: &EirExpr) -> Option<u64> {
        match expr {
            EirExpr::Ident(name) if name == self.index => Some(0),
            EirExpr::Ident(name) => self.aliases.get(name).copied(),
            EirExpr::Binary { op: Op::Add, .. } if self.offsets != Offsets::Disabled => {
                DriverExpr::from_eir_expr(expr)
                    .ok()?
                    .static_index_offset(self.index, |name| match self.bindings.get(name) {
                        Some(ParamValue::Nat(value)) => Some(*value),
                        _ => None,
                    })
            }
            _ => None,
        }
    }

    fn guard(&mut self, expr: &EirExpr) -> bool {
        match expr {
            EirExpr::Unary {
                op: EirUnaryOp::Not,
                expr,
            } => self.guard(expr),
            EirExpr::Binary {
                op: Op::AndAnd | Op::OrOr,
                left,
                right,
            } => self.guard(left) & self.guard(right),
            EirExpr::Binary {
                op: Op::Eq | Op::NotEq | Op::Lt | Op::LtEq | Op::Gt | Op::GtEq,
                left,
                right,
            } => {
                for (index, limit) in [(left, right), (right, left)] {
                    if let Some(offset) = self.index_offset(index)
                        && let Ok(limit) = number(&limit.fact_key(), &self.bindings)
                    {
                        if (self.range.end - 1).checked_add(offset).is_none() {
                            return false;
                        }
                        if !matches!(index.as_ref(), EirExpr::Ident(_)) {
                            self.offsets = Offsets::Used;
                        }
                        // i + offset can only reach or cross this limit at
                        // these iterations. A negative boundary is unreachable.
                        if let Some(n) = limit.checked_sub(offset) {
                            self.cuts.extend([n, n.saturating_add(1)]);
                        }
                        return true;
                    }
                }
                if !self.mentions_index(&expr.fact_key()) {
                    return true;
                }
                if self.offsets == Offsets::Disabled {
                    return false;
                }
                let Some(cuts) = partition::comparison_cuts(
                    left,
                    right,
                    self.index,
                    &self.bindings,
                    self.range.clone(),
                ) else {
                    return false;
                };
                self.offsets = Offsets::Used;
                self.cuts.extend(cuts);
                true
            }
            _ => !self.mentions_index(&expr.fact_key()),
        }
    }
}
