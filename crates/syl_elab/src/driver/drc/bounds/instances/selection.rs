//! Select generated scopes using each instance's lexical bindings.
mod condition;
mod iterations;
pub(super) use iterations::Budget;

use crate::{
    eir::{EirGuard, EirGuardFrame, EirGuardLabel, EirInstance, EirItem, EirModule},
    specialization::{Bindings, ParamValue, number},
};
use condition::condition;
use std::collections::{BTreeMap, BTreeSet};

type Choices = BTreeMap<EirGuardLabel, bool>;

// A branch in one replica can have a different value in its siblings.
// Record full paths below the first loop so that an active path survives
// later iterations without merging choices from unrelated replicas.
#[derive(Clone, Eq, PartialEq, Ord, PartialOrd)]
enum Step {
    Loop(EirGuardLabel),
    Branch(EirGuardLabel, bool),
}

#[derive(Default)]
pub(super) struct Selected {
    choices: Choices,
    generated: BTreeSet<Vec<Step>>,
}

impl Selected {
    pub(super) fn from_defaults(choices: Choices) -> Self {
        Self {
            choices,
            ..Self::default()
        }
    }

    pub(super) fn contains(&self, guard: &EirGuard) -> bool {
        let mut path = Vec::new();
        for frame in guard.frames() {
            let (label, arm) = match frame {
                EirGuardFrame::IfThen { label } => (label, true),
                EirGuardFrame::IfElse { label } => (label, false),
                EirGuardFrame::Loop { label, .. } => {
                    path.push(Step::Loop(label.clone()));
                    continue;
                }
            };
            if !path.is_empty() {
                path.push(Step::Branch(label.clone(), arm));
            } else if self.choices.get(label) != Some(&arm) {
                return false;
            }
        }
        path.is_empty() || self.generated.contains(&path)
    }
}

pub(super) fn defaults(module: &EirModule, bindings: &Bindings) -> Choices {
    let mut walker = Walker {
        selected: Selected::default(),
        budget: None,
        place: |_: &EirInstance, _: &Bindings| {},
    };
    walker.visit(module.items(), bindings.clone(), &mut Vec::new());
    walker.selected.choices
}

pub(super) fn active<'a>(
    module: &'a EirModule,
    bindings: &Bindings,
    budget: &mut Budget<'_>,
    place: impl FnMut(&'a EirInstance, &Bindings),
) -> Selected {
    let mut walker = Walker {
        selected: Selected::default(),
        budget: Some(budget),
        place,
    };
    walker.visit(module.items(), bindings.clone(), &mut Vec::new());
    walker.selected
}

struct Walker<'b, 'm, F> {
    selected: Selected,
    budget: Option<&'b mut Budget<'m>>,
    place: F,
}

impl<'a, F: FnMut(&'a EirInstance, &Bindings)> Walker<'_, '_, F> {
    fn visit(&mut self, items: &'a [EirItem], mut local: Bindings, path: &mut Vec<Step>) {
        if !path.is_empty() {
            self.selected.generated.insert(path.clone());
        }
        for item in items {
            match item {
                EirItem::CellExpansion(e) => self.visit(e.items(), local.clone(), path),
                EirItem::StaticParam { name, value, .. } => {
                    if let Ok(n) = number(&value.fact_key(), &local) {
                        local.insert(name.clone(), ParamValue::Nat(n));
                    } else {
                        local.remove(name);
                    }
                }
                EirItem::Instance(instance) => (self.place)(instance, &local),
                EirItem::SymbolicStaticIf {
                    cond,
                    label,
                    then_items,
                    else_items,
                    origin,
                } => {
                    if let Some(arm) = condition(cond, &local) {
                        let label = EirGuardLabel::new(label, origin.span());
                        let depth = path.len();
                        if depth == 0 {
                            self.selected.choices.insert(label, arm);
                        } else {
                            path.push(Step::Branch(label, arm));
                        }
                        let branch = if arm { then_items } else { else_items };
                        self.visit(branch, local.clone(), path);
                        path.truncate(depth);
                    } else if self.budget.is_none() {
                        // A nested arm can be inactive by default even
                        // when the enclosing choice is unknown.
                        self.visit(then_items, local.clone(), path);
                        self.visit(else_items, local.clone(), path);
                    }
                }
                EirItem::SymbolicStaticFor {
                    index,
                    start,
                    end,
                    label,
                    items,
                    origin,
                } => {
                    let mut nested = local.clone();
                    nested.remove(index);
                    let label = EirGuardLabel::new(label, origin.span());
                    let limits = number(&start.fact_key(), &local)
                        .ok()
                        .zip(number(&end.fact_key(), &local).ok());
                    let Some(budget) = &mut self.budget else {
                        // An empty default loop excludes every access in its
                        // body. An unknown range selects no particular index.
                        if let Some((lo, hi)) = limits {
                            self.selected.choices.insert(label, lo < hi);
                            if lo >= hi {
                                continue;
                            }
                        }
                        self.visit(items, nested, path);
                        continue;
                    };
                    let Some((lo, hi)) = limits.filter(|(lo, hi)| lo < hi) else {
                        continue;
                    };
                    path.push(Step::Loop(label));
                    for value in budget.iterations(items, index, lo..hi, &nested) {
                        if let Some(i) = value {
                            nested.insert(index.clone(), ParamValue::Nat(i));
                        } else {
                            nested.remove(index);
                        }
                        self.visit(items, nested.clone(), path);
                    }
                    path.pop();
                }
                _ => {}
            }
        }
    }
}
