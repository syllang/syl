use super::super::{TirType, TypePhaseChecker};
use crate::{
    CompileError, LoweringError, TirError,
    hir::{HirBodyExpr, HirExprNode},
};
use syl_span::Span;

// Inference picks one representative arm. Keep the failing expression as
// well, so a different arm's type is never attributed to the whole result.
pub(super) fn first_mismatch<'a>(
    expr: &'a HirBodyExpr,
    compatible: &impl Fn(&HirBodyExpr) -> bool,
) -> Option<&'a HirBodyExpr> {
    if let HirExprNode::Block(block) = &expr.node
        && let Some(tail) = &block.tail
    {
        return first_mismatch(tail, compatible);
    }
    match &expr.node {
        HirExprNode::Group(inner) => first_mismatch(inner, compatible),
        HirExprNode::Match { arms, .. } => arms
            .iter()
            .find_map(|arm| first_mismatch(&arm.value, compatible)),
        HirExprNode::Select { arms, .. } => arms
            .iter()
            .find_map(|arm| first_mismatch(&arm.value, compatible)),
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
        let (span, actual) = if !self.types_compatible_for_return(expected, &inferred, false) {
            (body.span(), Some(inferred))
        } else {
            // Only the failing arm conflicts. Its own branch check can already
            // explain this error, but a void call or block tail can lack one.
            if value.is_some()
                && errors.iter().any(|error| {
                    error.diagnostic().span == invalid.span()
                        && matches!(
                            error.kind(),
                            LoweringError::Tir(TirError::TypeMismatch { .. })
                        )
                })
            {
                return;
            }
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
