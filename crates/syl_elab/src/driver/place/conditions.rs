//! A small, typed subset of static branch conditions. Preserve the original
//! EIR label for all other expressions, including ambiguous expansion sites.
mod endpoints;
use super::DriverObjectTable;
use crate::eir::{EirBinaryOp, EirExpr, EirGuardLabel, EirItem, EirModule, EirUnaryOp};
pub(crate) use endpoints::LoopEndpoint;
use endpoints::StaticComparison;
use std::collections::{BTreeMap, BTreeSet};
use syl_hw::ObjectId;

#[derive(PartialEq, Eq)]
#[non_exhaustive]
pub(crate) enum StaticTest {
    Parameter(String),
    Equals(String, u64),
    Before(String, u64),
    Comparison(Box<StaticComparison>),
    Dependencies(BTreeSet<String>),
}

#[derive(PartialEq, Eq)]
#[non_exhaustive]
pub(crate) struct StaticChoice {
    pub(crate) test: StaticTest,
    pub(crate) positive: bool,
}

impl StaticChoice {
    fn parse(module: &EirModule, expr: &EirExpr) -> Option<Self> {
        Self::exact(module, expr).or_else(|| {
            let mut inputs = BTreeSet::new();
            collect_inputs(expr, &mut inputs)?;
            Some(Self {
                test: StaticTest::Dependencies(inputs),
                positive: true,
            })
        })
    }

    fn exact(module: &EirModule, expr: &EirExpr) -> Option<Self> {
        let (test, positive) = match expr {
            EirExpr::Unary {
                op: EirUnaryOp::Not,
                expr,
            } => {
                let mut inner = Self::exact(module, expr)?;
                inner.positive = !inner.positive;
                return Some(inner);
            }
            EirExpr::Ident(name)
                if module
                    .params()
                    .iter()
                    .any(|p| p.is_bool && p.name() == name) =>
            {
                (StaticTest::Parameter(name.clone()), true)
            }
            EirExpr::Binary { op, left, right } => {
                use EirBinaryOp::{Eq, Gt, GtEq, Lt, LtEq, NotEq};
                let (name, value, reversed) = match (left.as_ref(), right.as_ref()) {
                    (EirExpr::Ident(name), EirExpr::Int(n)) => (name, *n, false),
                    (EirExpr::Int(n), EirExpr::Ident(name)) => (name, *n, true),
                    _ => {
                        let comparison = StaticComparison::parse(*op, left, right)?;
                        return Some(Self {
                            test: StaticTest::Comparison(Box::new(comparison)),
                            positive: true,
                        });
                    }
                };
                // Normalize ordered comparisons to a half-open bound on the
                // generated index, accounting for the operand order.
                match (*op, reversed) {
                    (Eq | NotEq, _) => (StaticTest::Equals(name.clone(), value), *op == Eq),
                    (Lt, false) | (Gt, true) => (StaticTest::Before(name.clone(), value), true),
                    (GtEq, false) | (LtEq, true) => {
                        (StaticTest::Before(name.clone(), value), false)
                    }
                    (LtEq, false) | (GtEq, true) => (
                        StaticTest::Before(name.clone(), value.checked_add(1)?),
                        true,
                    ),
                    (Gt, false) | (Lt, true) => (
                        StaticTest::Before(name.clone(), value.checked_add(1)?),
                        false,
                    ),
                    _ => return None,
                }
            }
            _ => return None,
        };
        Some(Self { test, positive })
    }
}

// Even without proving the truth of a predicate we can prove that it
// is invariant along a particular axis. Unknown expressions conservatively
// depend on every enclosing loop, including references in width operands.
fn collect_inputs(expr: &EirExpr, inputs: &mut BTreeSet<String>) -> Option<()> {
    match expr {
        EirExpr::Ident(name) => {
            inputs.insert(name.clone());
        }
        EirExpr::Int(_) | EirExpr::Bool(_) | EirExpr::Zero => {}
        EirExpr::Unary { expr, .. } => collect_inputs(expr, inputs)?,
        EirExpr::Binary { left, right, .. } => {
            collect_inputs(left, inputs)?;
            collect_inputs(right, inputs)?;
        }
        EirExpr::Mux {
            cond,
            then_value,
            else_value,
        } => {
            collect_inputs(cond, inputs)?;
            collect_inputs(then_value, inputs)?;
            collect_inputs(else_value, inputs)?;
        }
        _ => return None,
    }
    Some(())
}

#[derive(Default)]
#[non_exhaustive]
pub(super) struct StaticChoices {
    by_label: BTreeMap<EirGuardLabel, Option<StaticChoice>>,
}

impl StaticChoices {
    fn collect(&mut self, module: &EirModule, items: &[EirItem]) {
        for item in items {
            match item {
                EirItem::SymbolicStaticIf {
                    cond,
                    label,
                    origin,
                    then_items,
                    else_items,
                } => {
                    let key = EirGuardLabel::new(label, origin.span());
                    let choice = StaticChoice::parse(module, cond);
                    self.by_label
                        .entry(key)
                        .and_modify(|old| {
                            if *old != choice {
                                *old = None;
                            }
                        })
                        .or_insert(choice);
                    self.collect(module, then_items);
                    self.collect(module, else_items);
                }
                EirItem::SymbolicStaticFor { items, .. } => self.collect(module, items),
                EirItem::CellExpansion(expansion) => self.collect(module, expansion.items()),
                _ => {}
            }
        }
    }
}

impl DriverObjectTable {
    pub(crate) fn index_choices(&mut self, module: &EirModule) {
        let mut choices = StaticChoices::default();
        choices.collect(module, module.items());
        if !choices.by_label.is_empty() {
            self.choices.insert(module.name().to_owned(), choices);
        }
    }

    pub(crate) fn choice(&self, root: ObjectId, label: &EirGuardLabel) -> Option<&StaticChoice> {
        let object = self.metadata.get(root.get())?;
        self.choices
            .get(&object.module)?
            .by_label
            .get(label)?
            .as_ref()
    }

    pub(crate) fn may_depend_on(&self, root: ObjectId, label: &EirGuardLabel, index: &str) -> bool {
        self.choice(root, label)
            .is_none_or(|choice| match &choice.test {
                StaticTest::Parameter(name)
                | StaticTest::Equals(name, _)
                | StaticTest::Before(name, _) => name == index,
                StaticTest::Comparison(comparison) => comparison.references(index),
                StaticTest::Dependencies(inputs) => inputs.contains(index),
            })
    }
}
