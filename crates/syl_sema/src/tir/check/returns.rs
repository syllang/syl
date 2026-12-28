use super::super::{Phase, TirType, TypePhaseChecker};
use crate::{
    CompileError, LoweringError, TirError,
    hir::{HirBodyExpr, HirExprNode},
};
use syl_span::Span;

// Inference picks one representative arm. Keep the failing expression as
// well, so a different arm's type is never attributed to the whole result.
pub(super) fn first_mismatch<'a>(
    expr: &'a HirBodyExpr,
    phase: Phase,
    compatible: &impl Fn(&HirBodyExpr) -> bool,
) -> Option<&'a HirBodyExpr> {
    if phase == Phase::Const
        && let HirExprNode::Block(block) = &expr.node
        && let Some(tail) = &block.tail
    {
        return first_mismatch(tail, phase, compatible);
    }
    match &expr.node {
        HirExprNode::Group(inner) => first_mismatch(inner, phase, compatible),
        HirExprNode::Match { arms, .. } => arms
            .iter()
            .find_map(|arm| first_mismatch(&arm.value, phase, compatible)),
        // A software select is already rejected as an invalid expression.
        HirExprNode::Select { arms, .. } if phase == Phase::Comb => arms
            .iter()
            .find_map(|arm| first_mismatch(&arm.value, phase, compatible)),
        _ => (!compatible(expr)).then_some(expr),
    }
}

impl TypePhaseChecker {
    pub(super) fn report_return_mismatch(
        &self,
        expected: &TirType,
        (body, inferred): (&HirBodyExpr, TirType),
        (invalid, value): (&HirBodyExpr, Option<TirType>),
        errors: &mut Vec<CompileError>,
    ) {
        let result_matches = self.types_compatible_for_return(expected, &inferred, false);
        // A conflicting arm may already have its own diagnostic. A void
        // call or a block tail, however, can be invisible to branch inference.
        if result_matches
            && value.is_some()
            && errors.iter().rev().any(|error| {
                error.diagnostic().span == invalid.span()
                    && matches!(
                        error.kind(),
                        LoweringError::Tir(TirError::TypeMismatch { .. })
                    )
            })
        {
            return;
        }
        // Report the whole result only when its inferred type describes the
        // failure. Inference can fall back to a contextual literal in another arm.
        let (span, actual) = if !result_matches
            && value
                .as_ref()
                .is_some_and(|ty| self.types_compatible_for_return(&inferred, ty, false))
        {
            (body.span(), Some(inferred))
        } else {
            (invalid.span(), value)
        };
        let (expected, actual) = match actual {
            Some(actual) => self.mismatch_labels(expected, &actual),
            None => (expected.label(), "void".into()),
        };
        errors.push(self.return_type_error(expected, actual, span));
    }

    pub(super) fn return_type_error(
        &self,
        expected: String,
        actual: String,
        span: Span,
    ) -> CompileError {
        let declaration = self.current_owner().ok().and_then(|owner| {
            self.hir
                .maps()
                .get(&owner)
                .and_then(|item| item.ret_ty.as_ref())
                .or_else(|| {
                    self.hir
                        .fns()
                        .get(&owner)
                        .and_then(|item| item.ret_ty.as_ref())
                })
        });
        CompileError::lowering_with_related(
            TirError::ReturnTypeMismatch { expected, actual },
            span,
            declaration.map(|ret| (ret.ty.span(), "return type declared here".into())),
        )
    }
}
