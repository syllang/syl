//! Propagate bindings parent first. Sharing one context per (module,
//! bindings) keeps repeated instances independent of the number of paths.
use super::{Bindings, ParamValue, Projection, concrete_parameters, selection};
use crate::{
    CompileError,
    driver::drc::cdc::{dependency_order, flatten},
    eir::{EirDesign, EirInstance, EirItem},
};
use selection::Visit;
use std::collections::{BTreeMap, BTreeSet};
use syl_span::Span;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Site {
    pub(super) instance: Span,
    pub(super) first: Span,
}

fn arguments(bindings: &Bindings) -> String {
    let values: Vec<_> = bindings
        .iter()
        .map(|(key, value)| match value {
            ParamValue::Nat(n) => format!("{key}={n}"),
            ParamValue::Bool(b) => format!("{key}={b}"),
        })
        .collect();
    if values.is_empty() {
        String::new()
    } else {
        format!("<{}>", values.join(", "))
    }
}

#[derive(Default)]
struct Calls(BTreeMap<Option<Site>, Visit>);

impl Calls {
    fn root(name: &str, bindings: &Bindings) -> Self {
        let visit = Visit {
            detail: format!("{name}{}", arguments(bindings)),
            pending: None,
        };
        Self(BTreeMap::from([(None, visit)]))
    }

    fn add(&mut self, parent: &Self, child: &EirInstance, local: &Visit, params: &Bindings) {
        let instance = child.origin().span();
        for (caller, path) in &parent.0 {
            let site = Site {
                instance,
                first: caller.map_or(instance, |site| site.first),
            };
            let visit = Visit {
                detail: format!(
                    "{}{}.{}{}",
                    path.detail,
                    local.detail,
                    child.source_name(),
                    arguments(params)
                ),
                pending: path.pending.or(local.pending),
            };
            Visit::record(&mut self.0, Some(site), &visit);
        }
    }
}

struct Finding {
    error: CompileError,
    unresolved: bool,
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
        let mut pending = BTreeMap::<_, BTreeMap<(Bindings, bool), Calls>>::new();
        let mut findings = BTreeMap::new();
        for &module in ordered.iter().rev() {
            let name = module.name();
            let mut contexts = pending.remove(name).unwrap_or_default();
            if let Some((root, parameters)) = entry {
                if root == name {
                    contexts.insert((parameters.clone(), true), Calls::root(name, parameters));
                }
            } else if !referenced.contains(name)
                && (parents.contains(name) || projections.contains_key(name))
            {
                let defaults = concrete_parameters(module, &[], &Bindings::new());
                let concrete = defaults.len() == module.params().len();
                let calls = Calls::root(name, &defaults);
                contexts.insert((defaults, concrete), calls);
            }
            for ((bindings, concrete), calls) in contexts {
                let choices =
                    selection::active(module, &bindings, budget, |instance, local, visit| {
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
                            .entry((params.clone(), concrete))
                            .or_default()
                            .add(&calls, instance, visit, &params);
                    });
                let Some(checks) = projections.get(name) else {
                    continue;
                };
                for (index, check) in checks.iter().enumerate() {
                    let Some(guard) = choices.visit(check.bounds.guard) else {
                        continue;
                    };
                    let width = super::number(check.width, &bindings).ok();
                    if width.is_some_and(|n| check.bounds.fits_width(n)) {
                        continue;
                    }
                    for (&site, call) in &calls.0 {
                        // check_place has already reported invalid defaults.
                        // Only deferred widths need a second look at an implicit root.
                        if site.is_none()
                            && entry.is_none()
                            && (!concrete
                                || check.bounds.root_width().is_some_and(|w| {
                                    matches!(
                                        w.projection(),
                                        crate::eir::ProjectionWidth::Default(_)
                                    )
                                }))
                        {
                            continue;
                        }
                        let reason = call.pending.or(guard.pending).or(width
                            .is_none()
                            .then_some("projection width could not be evaluated"));
                        let unresolved = reason.is_some();
                        if unresolved && !concrete {
                            continue;
                        }
                        let key = (name, site, index);
                        if findings
                            .get(&key)
                            .is_some_and(|f: &Finding| !f.unresolved || unresolved)
                        {
                            continue;
                        }
                        let detail = format!("{}{}", call.detail, guard.detail);
                        let error = check.error(
                            site,
                            name,
                            width,
                            Visit {
                                detail,
                                pending: reason,
                            },
                        );
                        findings.insert(key, Finding { error, unresolved });
                    }
                }
            }
        }
        findings
    };
    let mut budget = selection::Budget::new(&modules, projections);
    let mut findings = check_contexts(&mut budget);
    if findings.values().any(|f| f.unresolved)
        && let Some(mut direct) = budget.direct_fallback()
    {
        for (key, finding) in check_contexts(&mut direct) {
            if !finding.unresolved {
                findings.insert(key, finding);
            }
        }
    }
    let mut results: Vec<_> = findings.into_values().collect();
    results.sort_by_key(|f| f.unresolved);
    results.into_iter().map(|f| f.error).collect()
}
