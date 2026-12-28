//! Use a representative of each interval between static comparisons.
//! Only a directly forwarded index or a more complex expression requires
//! looking at individual iterations.
use crate::{
    eir::{EirBinaryOp as Op, EirExpr, EirItem, EirUnaryOp},
    specialization::{Bindings, number},
};
use std::{collections::BTreeSet, ops::Range};

// One budget for all extra replica visits in a DRC pass, including
// nested loops. Keep ordinary wiring independent of the trip count.
pub(in crate::driver::drc::bounds::instances) struct Budget(usize);

impl Default for Budget {
    fn default() -> Self {
        Self(10_000)
    }
}

impl Budget {
    fn reserve(&mut self, extra: u64, cost: usize) -> bool {
        if extra > (self.0 / cost) as u64 {
            return false;
        }
        self.0 -= extra as usize * cost;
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
        let mut plan = Plan {
            index,
            bindings,
            cost: 1 + bindings.len(),
            cuts: BTreeSet::from([range.start]),
        };
        if !plan.scan(items) {
            if self.reserve(extra, plan.cost) {
                return range.map(Some).collect();
            }
            // Retain concrete witnesses at both ends and at recognized
            // guard boundaries. No inference is made for intervening values.
            plan.cuts.insert(range.end - 1);
        }
        plan.cuts.retain(|n| range.contains(n));
        if self.reserve((plan.cuts.len() - 1) as u64, plan.cost) {
            plan.cuts.into_iter().map(Some).collect()
        } else {
            // A nonempty body still exists even if the index is unknown.
            vec![None]
        }
    }
}

struct Plan<'a> {
    index: &'a str,
    bindings: &'a Bindings,
    cost: usize,
    cuts: BTreeSet<u64>,
}

impl Plan<'_> {
    fn mentions_index(&self, text: &str) -> bool {
        text.split(|c: char| !c.is_alphanumeric() && c != '_')
            .any(|word| word == self.index)
    }

    fn scan(&mut self, items: &[EirItem]) -> bool {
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
                    simple &= !i.params().iter().any(|b| self.mentions_index(b.value()));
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
                    if matches!(index.as_ref(), EirExpr::Ident(name) if name == self.index)
                        && let Ok(n) = number(&limit.fact_key(), self.bindings)
                    {
                        // The truth of any direct comparison can only
                        // change on reaching the limit or passing it.
                        self.cuts.extend([n, n.saturating_add(1)]);
                        return true;
                    }
                }
                !self.mentions_index(&expr.fact_key())
            }
            _ => !self.mentions_index(&expr.fact_key()),
        }
    }
}
