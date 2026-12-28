//! A projection checked against the declared default also has to fit
//! each placement that supplies a concrete width.
use super::{DriverBoundsChecker, PlaceBounds};
use crate::{
    CompileError, DriverError,
    driver::DriverFacts,
    eir::{EirDesign, EirGuardFrame, EirGuardLabel, EirInstance, EirItem, EirModule, EirOrigin},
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
        let projections = Projection::for_reads(facts);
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
            let bindings = concrete_parameters(module, instance);
            if !seen.insert((name, bindings.clone())) {
                continue;
            }
            let choices = selected_branches(module, &bindings);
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
                EirItem::Instance(i) if !i.params().is_empty() => instances.push(i),
                _ => {}
            }
        }
    }
    instances
}

impl<'a> Projection<'a> {
    fn for_reads(facts: &'a DriverFacts) -> BTreeMap<&'a str, Vec<Self>> {
        let mut projections = BTreeMap::<_, Vec<_>>::new();
        for read in facts.reads() {
            let bounds = PlaceBounds::new(read.source_place(), read.guard(), facts.objects());
            if bounds.is_unprojected_place(bounds.place) {
                continue;
            }
            let Some(width) = bounds.root_width() else {
                continue;
            };
            if let Some(default) = width.default_width()
                && bounds.fits_width(default)
                && !bounds.symbolic_projection_is_proven()
            {
                projections
                    .entry(read.module())
                    .or_default()
                    .push(Projection {
                        width: width.source(),
                        origin: read.origin(),
                        bounds,
                    });
            }
        }
        projections
    }
}

// Evaluate explicit arguments outside the child scope. A symbolic override
// cannot be replaced with the default or another parameter of the child.
fn concrete_parameters(module: &EirModule, instance: &EirInstance) -> Bindings {
    let mut bindings = Bindings::new();
    for param in module.params() {
        let explicit = instance.params().iter().find(|b| b.name() == param.name());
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
