//! Propagate bindings parent first. Sharing one context per (module,
//! bindings) keeps repeated instances independent of the number of paths.
use super::{Bindings, Projection, concrete_parameters, default_branches, selection};
use crate::{
    CompileError,
    driver::drc::cdc::{dependency_order, flatten},
    eir::{EirDesign, EirInstance, EirItem},
};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy)]
pub(super) struct Site<'a> {
    pub(super) instance: &'a EirInstance,
    pub(super) first: &'a EirInstance,
}

pub(super) fn check(
    design: &EirDesign,
    projections: &BTreeMap<&str, Vec<Projection<'_>>>,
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

    let mut pending = BTreeMap::<_, BTreeMap<Bindings, Option<Site<'_>>>>::new();
    let mut errors = Vec::new();
    let mut budget = selection::Budget::default();
    for module in ordered.into_iter().rev() {
        let name = module.name();
        let mut contexts = pending.remove(name).unwrap_or_default();
        // Only entry modules start with their own defaults. A parent can
        // replace a child's default or leave an explicit override unknown.
        if !referenced.contains(name) && parents.contains(name) {
            let defaults = concrete_parameters(module, &[], &Bindings::new());
            contexts.insert(defaults, None);
        }
        for (bindings, site) in contexts {
            let choices = if !parents.contains(name)
                && site.is_some_and(|s| s.instance.params().is_empty())
            {
                selection::Selected::from_defaults(default_branches(module))
            } else {
                selection::active(module, &bindings, &mut budget, |instance, local| {
                    let child = instance.module();
                    if !projections.contains_key(child) && !parents.contains(child) {
                        return;
                    }
                    let Some(callee) = modules.get(child) else {
                        return;
                    };
                    let params = concrete_parameters(callee, instance.params(), local);
                    let first = site.map_or(instance, |s| s.first);
                    pending
                        .entry(child)
                        .or_default()
                        .entry(params)
                        .or_insert(Some(Site { instance, first }));
                })
            };
            if let (Some(site), Some(checks)) = (site, projections.get(name)) {
                errors.extend(
                    checks
                        .iter()
                        .filter_map(|p| p.check(site, &bindings, &choices)),
                );
            }
        }
    }
    errors
}
