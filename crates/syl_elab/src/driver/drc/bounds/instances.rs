//! A projection checked against the declared default also has to fit
//! each placement that supplies a concrete width.
mod hierarchy;

use super::{DriverBoundsChecker, PlaceBounds};
use crate::{
    CompileError, DriverError,
    driver::{DriveEffect, DriverFacts},
    eir::{
        EirBinaryOp, EirDesign, EirExpr, EirGuardFrame, EirGuardLabel, EirInstance, EirItem,
        EirModule, EirOrigin, EirParamBind, EirUnaryOp,
    },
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
        hierarchy::check(design, &projections)
    }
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

type Choices = BTreeMap<EirGuardLabel, bool>;

pub(super) fn default_branches(module: &EirModule) -> Choices {
    let defaults = concrete_parameters(module, &[], &Bindings::new());
    selected_items(module, &defaults, true, |_, _| {})
}

// Each selected block inherits the parent's static bindings. A declaration
// inside a branch or an inline cell must not leak into a sibling scope.
fn selected_items<'a>(
    module: &'a EirModule,
    bindings: &Bindings,
    visit_unknown_arms: bool,
    mut place: impl FnMut(&'a EirInstance, &Bindings),
) -> Choices {
    let mut choices = Choices::new();
    let mut pending = vec![(module.items(), bindings.clone())];
    while let Some((items, mut local)) = pending.pop() {
        for item in items {
            match item {
                EirItem::CellExpansion(e) => pending.push((e.items(), local.clone())),
                EirItem::StaticParam { name, value, .. } => {
                    if let Ok(n) = number(&value.fact_key(), &local) {
                        local.insert(name.clone(), ParamValue::Nat(n));
                    } else {
                        local.remove(name);
                    }
                }
                EirItem::Instance(instance) => place(instance, &local),
                EirItem::SymbolicStaticIf {
                    cond,
                    label,
                    then_items,
                    else_items,
                    origin,
                } => {
                    if let Some(selected) = condition(cond, &local) {
                        choices.insert(EirGuardLabel::new(label, origin.span()), selected);
                        let branch = if selected { then_items } else { else_items };
                        pending.push((branch, local.clone()));
                    } else if visit_unknown_arms {
                        // Default-width analysis can still prove a nested
                        // arm inactive while its enclosing guard is unknown.
                        pending.push((then_items, local.clone()));
                        pending.push((else_items, local.clone()));
                    }
                }
                _ => {}
            }
        }
    }
    choices
}

// A single decisive operand is sufficient even when a required
// parameter in the other operand has no binding yet.
fn condition(expr: &EirExpr, bindings: &Bindings) -> Option<bool> {
    match expr {
        EirExpr::Unary {
            op: EirUnaryOp::Not,
            expr,
        } => Some(!condition(expr, bindings)?),
        EirExpr::Binary {
            op: op @ (EirBinaryOp::AndAnd | EirBinaryOp::OrOr),
            left,
            right,
        } => {
            let decisive = *op == EirBinaryOp::OrOr;
            let lhs = condition(left, bindings);
            if lhs == Some(decisive) {
                return lhs;
            }
            let rhs = condition(right, bindings);
            if rhs == Some(decisive) {
                rhs
            } else {
                lhs.and(rhs)
            }
        }
        _ => number(&expr.fact_key(), bindings).ok().map(|n| n != 0),
    }
}

impl Projection<'_> {
    fn check(
        &self,
        site: hierarchy::Site<'_>,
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
        let mut related = vec![(
            self.origin.span(),
            "projection in the instantiated cell".into(),
        )];
        if site.first.origin().span() != site.instance.origin().span() {
            related.push((
                site.first.origin().span(),
                "parameters supplied by this placement".into(),
            ));
        }
        Some(CompileError::driver_error_with_related(
            DriverError::DriverPlaceOutOfBounds {
                place: self.bounds.place.display(),
                root: format!(
                    "{} in {} ({} bits)",
                    self.bounds.root_name(),
                    site.instance.module(),
                    width
                ),
            },
            site.instance.origin().span(),
            related,
        ))
    }
}
