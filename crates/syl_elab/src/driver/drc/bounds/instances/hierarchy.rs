//! Propagate bindings parent first. Sharing one context per (module,
//! bindings) keeps repeated instances independent of the number of paths.
use super::{Bindings, Projection, concrete_parameters, default_branches, selection};
use crate::{
    CompileError,
    driver::drc::cdc::{dependency_order, flatten},
    eir::{EirDesign, EirInstance, EirItem},
};
use std::collections::{BTreeMap, BTreeSet};
use syl_span::Span;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Site {
    pub(super) instance: Span,
    pub(super) first: Span,
}

#[derive(Default)]
struct Calls {
    explicit: bool,
    sites: BTreeSet<Site>,
}

impl Calls {
    fn add(&mut self, parent: &Self, child: &EirInstance) {
        self.explicit |= !child.params().is_empty();
        let instance = child.origin().span();
        if parent.sites.is_empty() {
            self.sites.insert(Site {
                instance,
                first: instance,
            });
        } else {
            self.sites.extend(parent.sites.iter().map(|site| Site {
                instance,
                first: site.first,
            }));
        }
    }
}

pub(super) fn check(
    design: &EirDesign,
    projections: &BTreeMap<&str, Vec<Projection<'_>>>,
    entry: Option<(&str, &Bindings)>,
) -> Vec<CompileError> {
    let ordered = dependency_order(design);
    let modules: BTreeMap<_, _> = ordered.iter().map(|m| (m.name(), *m)).collect();
    let mut referenced = BTreeSet::new();
    let mut parents = BTreeSet::new();
    for module in &ordered {
        let mut items = Vec::new();
        flatten(module.items(), &mut items);
        for item in items {
            if let EirItem::Instance(i) = item {
                referenced.insert(i.module());
                if projections.contains_key(i.module()) || parents.contains(i.module()) {
                    parents.insert(module.name());
                }
            }
        }
    }

    let check_contexts = |budget: &mut selection::Budget<'_>| {
        let mut pending = BTreeMap::<_, BTreeMap<Bindings, Calls>>::new();
        let mut errors = Vec::new();
        for &module in ordered.iter().rev() {
            let name = module.name();
            let mut contexts = pending.remove(name).unwrap_or_default();
            // Only entry modules start with their own defaults. A parent can
            // replace a child's default or leave an explicit override unknown.
            if let Some((root, parameters)) = entry {
                if root == name {
                    contexts.entry(parameters.clone()).or_default().explicit = true;
                }
            } else if !referenced.contains(name) && parents.contains(name) {
                let defaults = concrete_parameters(module, &[], &Bindings::new());
                contexts.entry(defaults).or_default();
            }
            let mut reported = BTreeSet::new();
            for (bindings, calls) in contexts {
                let choices = if !parents.contains(name) && !calls.explicit {
                    selection::Selected::from_defaults(default_branches(module))
                } else {
                    selection::active(module, &bindings, budget, |instance, local| {
                        let child = instance.module();
                        if !projections.contains_key(child) && !parents.contains(child) {
                            return;
                        }
                        let Some(callee) = modules.get(child) else {
                            return;
                        };
                        let params = concrete_parameters(callee, instance.params(), local);
                        pending
                            .entry(child)
                            .or_default()
                            .entry(params)
                            .or_default()
                            .add(&calls, instance);
                    })
                };
                if let Some(checks) = projections.get(name) {
                    for (index, check) in checks.iter().enumerate() {
                        let Some(width) = check.invalid_width(&bindings, &choices) else {
                            continue;
                        };
                        if calls.sites.is_empty() && entry.is_some() {
                            let span = check.origin.span();
                            errors.push(check.error(
                                Site {
                                    first: span,
                                    instance: span,
                                },
                                name,
                                width,
                            ));
                        }
                        // One diagnostic per source access and placement, even
                        // when thousands of different bindings fail at this site.
                        for &site in &calls.sites {
                            if reported.insert((site, index)) {
                                errors.push(check.error(site, name, width));
                            }
                        }
                    }
                }
            }
        }
        errors
    };

    let mut budget = selection::Budget::new(&modules);
    let errors = check_contexts(&mut budget);
    if errors.is_empty()
        && let Some(mut direct) = budget.direct_fallback()
    {
        return check_contexts(&mut direct);
    }
    errors
}
