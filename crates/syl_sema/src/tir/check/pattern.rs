use crate::{
    CompileError, TirError,
    tir::{TirType, TypePhaseChecker},
};
use std::collections::BTreeSet;
use syl_hir::{HirMatchArm, MirPattern, MirTypeRef};
use syl_span::Span;

fn invalid(reason: impl Into<String>, span: Span) -> CompileError {
    CompileError::lowering_at(
        TirError::InvalidMatch {
            reason: reason.into(),
        },
        span,
    )
}

impl TypePhaseChecker {
    pub(super) fn check_patterns(
        &self,
        target: &syl_hir::HirBodyExpr,
        ty: &TirType,
        arms: &[HirMatchArm],
        errors: &mut Vec<CompileError>,
    ) {
        let span = target.span();
        if arms.is_empty() {
            errors.push(CompileError::lowering_at(TirError::MatchRequiresArm, span));
            return;
        }
        let enum_def = ty
            .definition()
            .filter(|id| self.hir.enums().contains_key(id));
        let enumeration = enum_def.and_then(|id| self.hir.enums().get(&id));
        let mut variants = BTreeSet::new();
        let mut numbers = BTreeSet::new();
        let mut wildcard = false;
        for arm in arms {
            let (pattern_span, number) = match &arm.pattern {
                MirPattern::Wildcard(s) => (*s, None),
                MirPattern::Bool(v, s) => (*s, Some(i128::from(*v))),
                MirPattern::Int(n, s) => (*s, Some(i128::from(*n))),
                MirPattern::NegativeInt(n, s) => (*s, Some(-i128::from(*n))),
                MirPattern::Path(_, s) | MirPattern::Ident(_, s) | MirPattern::Unsupported(s) => {
                    (*s, None)
                }
                _ => {
                    errors.push(invalid("unsupported pattern", span));
                    continue;
                }
            };
            if wildcard {
                errors.push(invalid("unreachable arm after wildcard", pattern_span));
            }
            if matches!(arm.pattern, MirPattern::Wildcard(_)) {
                wildcard = true;
                continue;
            }
            // Software nat matches also permit an irrefutable binding.
            if matches!(ty, TirType::Nat)
                && matches!(arm.pattern, MirPattern::Ident(..))
                && self
                    .current_owner
                    .is_some_and(|owner| self.hir.fns().contains_key(&owner))
            {
                wildcard = true;
                continue;
            }
            if let Some(n) = number {
                if matches!(arm.pattern, MirPattern::Bool(..)) && !matches!(ty, TirType::Bool) {
                    errors.push(CompileError::lowering_at(
                        TirError::BoolInHardwareValue,
                        pattern_span,
                    ));
                    continue;
                }
                let valid = match &arm.pattern {
                    MirPattern::Bool(..) => matches!(ty, TirType::Bool),
                    MirPattern::NegativeInt(..) => matches!(ty, TirType::SInt { .. }),
                    _ => matches!(
                        ty,
                        TirType::Nat
                            | TirType::Bit
                            | TirType::UInt { .. }
                            | TirType::Bits { .. }
                            | TirType::SInt { .. }
                    ),
                };
                if !valid {
                    errors.push(CompileError::lowering_at(
                        TirError::TypeMismatch {
                            expected: ty.label(),
                            actual: format!("pattern {n}"),
                        },
                        pattern_span,
                    ));
                } else if let Err(e) = self.check_range(ty, n, pattern_span) {
                    errors.push(e);
                } else if !numbers.insert(n) {
                    errors.push(invalid(format!("duplicate pattern {n}"), pattern_span));
                }
                continue;
            }
            if let MirPattern::Path(path, _) = &arm.pattern
                && let Some((variant, prefix)) = path.split_last()
            {
                let qualified = prefix.is_empty()
                    || self.current_owner.and_then(|owner| {
                        self.hir.type_def_for_mir_type(
                            owner,
                            &MirTypeRef::path_type(prefix.to_vec(), pattern_span),
                        )
                    }) == enum_def;
                if !qualified
                    || !enumeration.is_some_and(|e| e.variants.iter().any(|v| v.name == *variant))
                {
                    errors.push(invalid(
                        format!("unknown variant .{} for {}", path.join("."), ty.label()),
                        pattern_span,
                    ));
                } else if !variants.insert(variant) {
                    errors.push(invalid(
                        format!("duplicate variant .{variant}"),
                        pattern_span,
                    ));
                }
            } else {
                errors.push(invalid(
                    format!("expected a {} pattern or _", ty.label()),
                    pattern_span,
                ));
            }
        }
        if wildcard {
            return;
        }
        if matches!(ty, TirType::Nat) {
            if let Ok(Some(n)) = self.hardware_integer(target)
                && !numbers.contains(&n)
            {
                errors.push(invalid(format!("non-exhaustive match, missing {n}"), span));
            }
        } else if let Some(item) = enumeration {
            let missing = item
                .variants
                .iter()
                .filter(|v| !variants.contains(&v.name))
                .map(|v| format!(".{}", v.name))
                .collect::<Vec<_>>();
            if !missing.is_empty() {
                errors.push(invalid(
                    format!(
                        "non-exhaustive match on {} missing {}",
                        ty.label(),
                        missing.join(", ")
                    ),
                    span,
                ));
            }
        } else if !matches!(ty, TirType::Unknown | TirType::Nat) {
            let width = if matches!(ty, TirType::Bool) {
                Some(1)
            } else {
                self.hardware_width(ty)
            };
            if !width.is_some_and(|w| w <= 8 && numbers.len() == 1usize << w) {
                errors.push(invalid(
                    format!(
                        "non-exhaustive match on {}, add a final _ => arm",
                        ty.label()
                    ),
                    span,
                ));
            }
        }
    }
}
