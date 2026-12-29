//! A small, typed subset of static branch conditions. Preserve the original
//! EIR label for all other expressions, including ambiguous expansion sites.
mod endpoints;
use super::DriverObjectTable;
use crate::eir::{EirBinaryOp, EirExpr, EirGuardLabel, EirItem, EirModule, EirUnaryOp};
pub(crate) use endpoints::LoopEndpoint;
use endpoints::StaticComparison;
use std::collections::BTreeMap;
use syl_hw::ObjectId;

#[derive(PartialEq, Eq)]
#[non_exhaustive]
pub(crate) enum StaticTest {
    Parameter(String),
    Equals(String, u64),
    Comparison(Box<StaticComparison>),
}

#[derive(PartialEq, Eq)]
#[non_exhaustive]
pub(crate) struct StaticChoice {
    pub(crate) test: StaticTest,
    pub(crate) positive: bool,
}

impl StaticChoice {
    fn parse(module: &EirModule, expr: &EirExpr) -> Option<Self> {
        let (test, positive) = match expr {
            EirExpr::Unary {
                op: EirUnaryOp::Not,
                expr,
            } => {
                let mut inner = Self::parse(module, expr)?;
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
                if matches!(op, EirBinaryOp::Eq | EirBinaryOp::NotEq)
                    && let (EirExpr::Ident(name), EirExpr::Int(value))
                    | (EirExpr::Int(value), EirExpr::Ident(name)) =
                        (left.as_ref(), right.as_ref())
                {
                    (
                        StaticTest::Equals(name.clone(), *value),
                        *op == EirBinaryOp::Eq,
                    )
                } else {
                    let comparison = StaticComparison::parse(*op, left, right)?;
                    (StaticTest::Comparison(Box::new(comparison)), true)
                }
            }
            _ => return None,
        };
        Some(Self { test, positive })
    }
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
        let (module, _) = self.bounds.get(root.get())?;
        self.choices.get(module)?.by_label.get(label)?.as_ref()
    }
}
