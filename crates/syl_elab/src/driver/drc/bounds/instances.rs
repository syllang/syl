//! A projection checked against the declared default also has to fit
//! each placement that supplies a concrete width.
mod hierarchy;
mod selection;

use super::{DriverBoundsChecker, PlaceBounds};
use crate::{
    CompileError, DriverError,
    driver::{DriveEffect, DriverFacts},
    eir::{EirDesign, EirGuardLabel, EirModule, EirOrigin, EirParamBind},
    specialization::{Bindings, ParamValue, number},
};
use std::collections::BTreeMap;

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
        hierarchy::check(design, &projections, None)
    }
}

pub(crate) fn check_instance(
    design: &EirDesign,
    facts: &DriverFacts,
    entry: &str,
    parameters: &Bindings,
) -> Result<(), CompileError> {
    let projections = Projection::collect(facts);
    if !projections.is_empty()
        && let Some(error) = hierarchy::check(design, &projections, Some((entry, parameters)))
            .into_iter()
            .next()
    {
        return Err(error);
    }
    Ok(())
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
            if width.projection() != crate::eir::ProjectionWidth::Universal
                && !bounds.symbolic_projection_is_proven()
                && bounds.fits_width(u64::MAX)
            {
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
fn concrete_parameters(module: &EirModule, params: &[EirParamBind], parent: &Bindings) -> Bindings {
    let mut bindings = Bindings::new();
    for param in module.params() {
        let explicit = params.iter().find(|b| b.name() == param.name());
        let value = if let Some(bind) = explicit {
            number(bind.value(), parent).ok()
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

pub(super) fn default_branches(module: &EirModule) -> BTreeMap<EirGuardLabel, bool> {
    let defaults = concrete_parameters(module, &[], &Bindings::new());
    selection::defaults(module, &defaults)
}

impl Projection<'_> {
    fn error(
        &self,
        site: Option<hierarchy::Site>,
        module: &str,
        width: Option<u64>,
        visit: selection::Visit,
    ) -> CompileError {
        let mut related = Vec::new();
        let mut span = self.origin.span();
        if let Some(site) = site {
            span = site.instance;
            related.push((
                self.origin.span(),
                "projection in the instantiated cell".into(),
            ));
            if site.first != site.instance {
                related.push((site.first, "parameters supplied by this placement".into()));
            }
        }
        let extent = width
            .map(|n| format!("{n} bits"))
            .unwrap_or_else(|| "width unknown".to_owned());
        let selection::Visit { detail, pending } = visit;
        let place = self.bounds.place.display();
        let root = format!(
            "{} in {module} ({extent}) at {detail}",
            self.bounds.root_name()
        );
        let error = match pending {
            Some(reason) => DriverError::BoundsUnresolved {
                place,
                root,
                reason: reason.into(),
            },
            None => DriverError::DriverPlaceOutOfBounds { place, root },
        };
        CompileError::driver_error_with_related(error, span, related)
    }
}
