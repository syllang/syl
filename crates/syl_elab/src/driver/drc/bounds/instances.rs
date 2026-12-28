//! A projection checked against the declared default also has to fit
//! each placement that supplies a concrete width.
use super::{DriverBoundsChecker, PlaceBounds};
use crate::{
    CompileError, DriverError,
    driver::{DriveEffect, DriverFacts},
    eir::{
        EirDesign, EirGuardFrame, EirGuardLabel, EirInstance, EirItem, EirModule, EirOrigin,
        EirParamBind,
    },
    specialization::{Bindings, ParamValue, number},
};
use std::collections::{BTreeMap, BTreeSet};

struct Projection<'a> {
    bounds: PlaceBounds<'a>,
    width: &'a str,
    origin: &'a EirOrigin,
}

impl DriverBoundsChecker<'_> {
    pub(in crate::driver::drc) fn check_instances(
        design: &EirDesign,
        facts: &DriverFacts,
    ) -> Vec<CompileError> {
        let projections = Projection::collect(facts);
        if projections.is_empty() {
            return vec![];
        }

        let modules: BTreeMap<_, _> = design.modules().iter().map(|m| (m.name(), m)).collect();
        let mut seen = BTreeSet::new();
        let mut errors = Vec::new();
        for instance in direct_instances(design) {
            let name = instance.module();
            let (Some(checks), Some(module)) = (projections.get(name), modules.get(name)) else {
                continue;
            };
            let bindings = concrete_parameters(module, instance.params());
            if !seen.insert((name, bindings.clone())) {
                continue;
            }
            let choices = if instance.params().is_empty() {
                default_branches(module)
            } else {
                selected_branches(module, &bindings)
            };
            errors.extend(
                checks
                    .iter()
                    .filter_map(|p| p.check(instance, &bindings, &choices)),
            );
        }
        errors
    }
}

// Skip placements inside unresolved generate blocks. They might not
// exist for the parent specialization that would reach them.
fn direct_instances(design: &EirDesign) -> Vec<&EirInstance> {
    let mut instances = Vec::new();
    let mut pending: Vec<_> = design.modules().iter().map(EirModule::items).collect();
    while let Some(items) = pending.pop() {
        for item in items {
            match item {
                EirItem::CellExpansion(e) => pending.push(e.items()),
                EirItem::Instance(i) => instances.push(i),
                _ => {}
            }
        }
    }
    instances
}

impl<'a> Projection<'a> {
    fn collect(facts: &'a DriverFacts) -> BTreeMap<&'a str, Vec<Self>> {
        let mut projections = BTreeMap::<_, Vec<_>>::new();
        let reads = facts.reads().iter().map(|read| {
            (
                read.module(),
                read.source_place(),
                read.guard(),
                read.origin(),
            )
        });
        let writes = facts.drives().iter().map(|drive| {
            let target = match drive.effect() {
                DriveEffect::Continuous => drive.target_place(),
                DriveEffect::Next { storage_target } => storage_target,
            };
            (drive.module(), target, drive.guard(), drive.origin())
        });
        for (module, place, guard, origin) in reads.chain(writes) {
            let bounds = PlaceBounds::new(place, guard, facts.objects());
            if bounds.is_unprojected_place(bounds.place) {
                continue;
            }
            let Some(width) = bounds.root_width() else {
                continue;
            };
            // An access inactive in the default configuration can become
            // active on an override, even when it exceeds the default width.
            if width.default_width().is_some() && !bounds.symbolic_projection_is_proven() {
                projections.entry(module).or_default().push(Projection {
                    width: width.source(),
                    origin,
                    bounds,
                });
            }
        }
        projections
    }
}

// Evaluate explicit arguments outside the child scope. A symbolic override
// cannot be replaced with the default or another parameter of the child.
fn concrete_parameters(module: &EirModule, params: &[EirParamBind]) -> Bindings {
    let mut bindings = Bindings::new();
    for param in module.params() {
        let explicit = params.iter().find(|b| b.name() == param.name());
        let value = if let Some(bind) = explicit {
            number(bind.value(), &Bindings::new()).ok()
        } else if param.default_expr.is_some() {
            number(param.default(), &bindings).ok()
        } else {
            None
        };
        if let Some(value) = value {
            let value = if param.is_bool {
                ParamValue::Bool(value != 0)
            } else {
                ParamValue::Nat(value)
            };
            bindings.insert(param.name().into(), value);
        }
    }
    bindings
}

type Choices = BTreeMap<EirGuardLabel, bool>;

pub(super) fn default_branches(module: &EirModule) -> Choices {
    selected_branches(module, &concrete_parameters(module, &[]))
}

fn selected_branches(module: &EirModule, bindings: &Bindings) -> Choices {
    let mut choices = Choices::new();
    let mut pending = vec![module.items()];
    while let Some(items) = pending.pop() {
        for item in items {
            match item {
                EirItem::CellExpansion(e) => pending.push(e.items()),
                EirItem::SymbolicStaticIf {
                    cond,
                    label,
                    then_items,
                    else_items,
                    origin,
                } => {
                    if let Ok(value) = number(&cond.fact_key(), bindings) {
                        choices.insert(EirGuardLabel::new(label, origin.span()), value != 0);
                        pending.push(if value != 0 { then_items } else { else_items });
                    }
                }
                _ => {}
            }
        }
    }
    choices
}

impl Projection<'_> {
    fn check(
        &self,
        instance: &EirInstance,
        bindings: &Bindings,
        choices: &Choices,
    ) -> Option<CompileError> {
        // Never specialize a projection from a branch or replica that
        // might be absent for these arguments.
        if !self.bounds.guard.frames().iter().all(|frame| match frame {
            EirGuardFrame::IfThen { label } => choices.get(label) == Some(&true),
            EirGuardFrame::IfElse { label } => choices.get(label) == Some(&false),
            EirGuardFrame::Loop { .. } => false,
        }) {
            return None;
        }
        let width = number(self.width, bindings).ok()?;
        if self.bounds.fits_width(width) {
            return None;
        }
        Some(CompileError::driver_error_with_related(
            DriverError::DriverPlaceOutOfBounds {
                place: self.bounds.place.display(),
                root: format!(
                    "{} in {} ({} bits)",
                    self.bounds.root_name(),
                    instance.module(),
                    width
                ),
            },
            instance.origin().span(),
            vec![(
                self.origin.span(),
                "projection in the instantiated cell".into(),
            )],
        ))
    }
}
