//! Select generated scopes using each instance's lexical bindings.
mod condition;
mod iterations;
pub(super) use iterations::Budget;

use crate::{
    eir::{EirGuard, EirGuardFrame, EirGuardLabel, EirInstance, EirItem, EirModule},
    specialization::{Bindings, ParamValue, number},
};
use condition::condition;
use std::collections::BTreeMap;

type Choices = BTreeMap<EirGuardLabel, bool>;

#[derive(Clone, Eq, PartialEq, Ord, PartialOrd)]
enum Step {
    Loop(EirGuardLabel),
    Branch(EirGuardLabel, bool),
}

/// An exact visit proves reachability. A speculative visit keeps an
/// obligation alive, but cannot by itself prove an out-of-bounds access.
#[derive(Clone, Default)]
pub(super) struct Visit {
    pub detail: String,
    pub pending: Option<&'static str>,
}

impl Visit {
    pub(super) fn record<K: Ord>(map: &mut BTreeMap<K, Self>, key: K, visit: &Self) {
        use std::collections::btree_map::Entry;
        match map.entry(key) {
            Entry::Vacant(v) => {
                v.insert(visit.clone());
            }
            Entry::Occupied(mut o) if o.get().pending.is_some() && visit.pending.is_none() => {
                o.insert(visit.clone());
            }
            _ => {}
        }
    }

    fn extend(&self, detail: String, reason: Option<&'static str>) -> Self {
        Self {
            detail: format!("{}[{detail}]", self.detail),
            pending: self.pending.or(reason),
        }
    }
}

// Key by the full path. Choices from separate replicas cannot be combined.
#[derive(Default)]
pub(super) struct Selected {
    defaults: Choices,
    paths: BTreeMap<Vec<Step>, Visit>,
}

impl Selected {
    pub(super) fn visit(&self, guard: &EirGuard) -> Option<&Visit> {
        let path: Vec<_> = guard
            .frames()
            .iter()
            .map(|frame| match frame {
                EirGuardFrame::IfThen { label } => Step::Branch(label.clone(), true),
                EirGuardFrame::IfElse { label } => Step::Branch(label.clone(), false),
                EirGuardFrame::Loop { label, .. } => Step::Loop(label.clone()),
            })
            .collect();
        self.paths.get(&path)
    }
}

pub(super) fn defaults(module: &EirModule, bindings: &Bindings) -> Choices {
    let mut walker = Walker {
        selected: Selected::default(),
        budget: None,
        place: |_: &EirInstance, _: &Bindings, _: &Visit| {},
    };
    walker.visit(
        module.items(),
        bindings.clone(),
        &mut Vec::new(),
        &Visit::default(),
    );
    walker.selected.defaults
}

pub(super) fn active<'a>(
    module: &'a EirModule,
    bindings: &Bindings,
    budget: &mut Budget<'_>,
    place: impl FnMut(&'a EirInstance, &Bindings, &Visit),
) -> Selected {
    let mut walker = Walker {
        selected: Selected::default(),
        budget: Some(budget),
        place,
    };
    walker.visit(
        module.items(),
        bindings.clone(),
        &mut Vec::new(),
        &Visit::default(),
    );
    walker.selected
}

struct Walker<'b, 'm, F> {
    selected: Selected,
    budget: Option<&'b mut Budget<'m>>,
    place: F,
}

impl<'a, F: FnMut(&'a EirInstance, &Bindings, &Visit)> Walker<'_, '_, F> {
    fn visit(
        &mut self,
        items: &'a [EirItem],
        mut local: Bindings,
        path: &mut Vec<Step>,
        visit: &Visit,
    ) {
        if self.budget.is_some() {
            Visit::record(&mut self.selected.paths, path.clone(), visit);
        }
        for item in items {
            match item {
                EirItem::CellExpansion(e) => self.visit(e.items(), local.clone(), path, visit),
                EirItem::StaticParam { name, value, .. } => {
                    if let Ok(n) = number(&value.fact_key(), &local) {
                        local.insert(name.clone(), ParamValue::Nat(n));
                    } else {
                        local.remove(name);
                    }
                }
                EirItem::Instance(instance) => (self.place)(instance, &local, visit),
                EirItem::SymbolicStaticIf {
                    cond,
                    label,
                    then_items,
                    else_items,
                    origin,
                } => {
                    let choice = condition(cond, &local);
                    let label = EirGuardLabel::new(label, origin.span());
                    if self.budget.is_none()
                        && let Some(arm) = choice
                    {
                        self.selected.defaults.insert(label.clone(), arm);
                    }
                    // Keep both arms separate unless an operand rules one out.
                    for (arm, branch) in [(true, then_items), (false, else_items)] {
                        if choice == Some(!arm) {
                            continue;
                        }
                        let reason = choice.is_none().then_some("guard could not be evaluated");
                        let nested = visit.extend(format!("{}={arm}", cond.fact_key()), reason);
                        path.push(Step::Branch(label.clone(), arm));
                        self.visit(branch, local.clone(), path, &nested);
                        path.pop();
                    }
                }
                EirItem::SymbolicStaticFor {
                    index,
                    start,
                    end,
                    label,
                    items,
                    origin,
                    source_index,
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
                            self.selected.defaults.insert(label, lo < hi);
                            if lo >= hi {
                                continue;
                            }
                        }
                        self.visit(items, nested, path, visit);
                        continue;
                    };
                    let values = match limits {
                        Some((lo, hi)) if lo >= hi => continue,
                        Some((lo, hi)) if visit.pending.is_none() => {
                            budget.iterations(items, index, lo..hi, &nested)
                        }
                        _ => vec![None],
                    };
                    path.push(Step::Loop(label));
                    for value in values {
                        let child = if let Some(i) = value {
                            nested.insert(index.clone(), ParamValue::Nat(i));
                            visit.extend(format!("{source_index}={i}"), None)
                        } else {
                            nested.remove(index);
                            let reason = if limits.is_some() {
                                "iteration budget exhausted before all guard intervals were checked"
                            } else {
                                "loop range could not be evaluated"
                            };
                            visit.extend(format!("{source_index}=?"), Some(reason))
                        };
                        self.visit(items, nested.clone(), path, &child);
                    }
                    path.pop();
                }
                _ => {}
            }
        }
    }
}
