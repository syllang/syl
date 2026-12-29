//! Use a representative of each interval between static comparisons.
//! Only a directly forwarded index or a more complex expression requires
//! looking at individual iterations.
#[cfg(test)]
mod partition;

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
    forwarded: BTreeMap<(String, String), BTreeSet<u64>>,
}

impl<'a> Budget<'a> {
    pub(in crate::driver::drc::bounds::instances) fn new(
        modules: &'a BTreeMap<&'a str, &'a EirModule>,
    ) -> Self {
        Self {
            remaining: 10_000,
            limited: false,
            offsets: Offsets::Enabled,
            modules,
            forwarded: BTreeMap::new(),
        }
    }

    // Extra cut points can exhaust the shared budget, or leave enough
    // room for an earlier loop to expand at the expense of a later one.
    // Keep an independent allowance for direct comparisons in either case.
    pub(in crate::driver::drc::bounds::instances) fn direct_fallback(&self) -> Option<Self> {
        (self.limited && self.offsets == Offsets::Used).then(|| Self {
            offsets: Offsets::Disabled,
            ..Self::new(self.modules)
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
        let mut plan = Plan::new(index, bindings, self.offsets);
        plan.cuts.insert(range.start);
        let simple = plan.scan(items);
        self.offsets = plan.offsets;
        if !simple {
            if self.reserve(extra, plan.cost) {
                return range.map(Some).collect();
            }
            // Retain concrete witnesses at both ends and at recognized
            // guard boundaries. No inference is made for intervening values.
            plan.cuts.insert(range.end - 1);
            // A directly forwarded index can select an arm in the child.
            // Reuse only comparisons with constant limits, one level down.
            for (module, param) in plan.forwarded {
                let Some(child) = self.modules.get(module) else {
                    continue;
                };
                let cuts = self
                    .forwarded
                    .entry((module.to_owned(), param.to_owned()))
                    .or_insert_with(|| {
                        let empty = Bindings::new();
                        let mut child_plan = Plan::new(param, &empty, self.offsets);
                        child_plan.scan(child.items());
                        self.offsets = child_plan.offsets;
                        child_plan.cuts
                    });
                plan.cuts.extend(cuts.iter().copied());
            }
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
    bindings: &'a Bindings,
    cost: usize,
    cuts: BTreeSet<u64>,
    forwarded: BTreeSet<(&'a str, &'a str)>,
}

impl<'a> Plan<'a> {
    fn new(index: &'a str, bindings: &'a Bindings, offsets: Offsets) -> Self {
        Self {
            offsets,
            index,
            bindings,
            cost: 1 + bindings.len(),
            cuts: BTreeSet::new(),
            forwarded: BTreeSet::new(),
        }
    }

    fn mentions_index(&self, text: &str) -> bool {
        text.split(|c: char| !c.is_alphanumeric() && c != '_')
            .any(|word| word == self.index)
    }

    fn scan(&mut self, items: &'a [EirItem]) -> bool {
        let mut simple = true;
        self.cost += items.len();
        for item in items {
            match item {
                EirItem::CellExpansion(e) => simple &= self.scan(e.items()),
                EirItem::StaticParam { value, .. } => {
                    simple &= !self.mentions_index(&value.fact_key())
                }
                EirItem::Instance(i) => {
                    self.cost += i.params().len();
                    for bind in i.params() {
                        if bind.value() == self.index {
                            self.forwarded.insert((i.module(), bind.name()));
                        }
                        simple &= !self.mentions_index(bind.value());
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
                    start, end, items, ..
                } => {
                    simple &= !self.mentions_index(&start.fact_key())
                        && !self.mentions_index(&end.fact_key());
                    simple &= self.scan(items);
                }
                _ => {}
            }
        }
        simple
    }

    fn index_offset(&self, expr: &EirExpr) -> Option<u64> {
        match expr {
            EirExpr::Ident(name) if name == self.index => Some(0),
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
                        && let Ok(limit) = number(&limit.fact_key(), self.bindings)
                    {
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
                !self.mentions_index(&expr.fact_key())
            }
            _ => !self.mentions_index(&expr.fact_key()),
        }
    }
}
