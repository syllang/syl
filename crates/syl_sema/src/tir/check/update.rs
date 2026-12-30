//! Static bundle updates are values. Never resolve their labels as places.
use super::TypePhaseChecker;
use crate::{
    CompileError, TirError,
    hir::{HirBodyExpr, HirCallArg, HirExprNode},
    tir::TirType,
};
use std::collections::BTreeMap;
use syl_span::Span;

impl TypePhaseChecker {
    pub(super) fn check_update(
        &self,
        callee: &HirBodyExpr,
        args: &[HirCallArg],
        errors: &mut Vec<CompileError>,
    ) -> Result<(), CompileError> {
        let [base, changes @ ..] = args else {
            return Err(shape_error(callee.span()));
        };
        if base.name.is_some()
            || changes.is_empty()
            || !matches!(callee.node, HirExprNode::Ident(_))
        {
            return Err(shape_error(callee.span()));
        }
        let ty = self.infer_expr_type(self.current_owner()?, &base.value);
        if !self.update_bundle(&ty) {
            return Err(CompileError::lowering_with_related(
                TirError::TypeMismatch {
                    expected: "bundle".into(),
                    actual: ty.label(),
                },
                base.span(),
                [(callee.span(), "base of update".into())],
            ));
        }
        let mut seen = BTreeMap::new();
        for arg in changes {
            let Some(path) = arg.name.as_deref() else {
                errors.push(shape_error(arg.span()));
                continue;
            };
            let label = arg
                .label_spans
                .first()
                .zip(arg.label_spans.last())
                .map_or(arg.span(), |(first, last)| first.join(*last));
            if let Some((first, span)) = conflict(&seen, path) {
                errors.push(CompileError::lowering_with_related(
                    TirError::DuplicateAggregateField {
                        ty: ty.label(),
                        field: path.into(),
                    },
                    label,
                    [(span, format!("overlapping update of {first}"))],
                ));
                continue;
            }
            seen.insert(path, label);
            let mut current = ty.clone();
            let mut declaration = base.span();
            let mut fields = path.split('.').enumerate().peekable();
            while let Some((i, field)) = fields.next() {
                let Some(decl) = current
                    .definition()
                    .and_then(|id| self.hir.bundles().get(&id))
                    .filter(|_| self.update_bundle(&current))
                    .and_then(|bundle| bundle.fields.iter().find(|f| f.name == field))
                else {
                    errors.push(CompileError::lowering_with_related(
                        TirError::UnknownAggregateField {
                            ty: current.label(),
                            field: field.into(),
                        },
                        arg.label_spans.get(i).copied().unwrap_or(label),
                        [(
                            declaration,
                            format!("receiver has type {}", current.label()),
                        )],
                    ));
                    break;
                };
                declaration = decl.span;
                let Some(next) = self.field_type_from_decl(&current, &decl.ty) else {
                    errors.push(shape_error(label));
                    break;
                };
                current = next;
                if fields.peek().is_none()
                    && let Err(error) = self.check_hardware_type(&current, &arg.value)
                {
                    errors.push(CompileError::lowering_with_related(
                        error.kind().clone(),
                        error.diagnostic().span,
                        [(declaration, format!("{path} declared here"))],
                    ));
                }
            }
        }
        Ok(())
    }

    fn update_bundle(&self, ty: &TirType) -> bool {
        matches!(ty, TirType::Named { def: Some(id), .. } if self.hir.bundles().contains_key(id))
    }
}

fn shape_error(span: Span) -> CompileError {
    CompileError::lowering_at(
        TirError::TypeMismatch {
            expected: "update(bundle, field: value, ...)".into(),
            actual: "invalid update arguments".into(),
        },
        span,
    )
}

// Dots delimit fields: "tag" and "tags" are disjoint. A prefix lookup
// also catches descendants when the ancestor is written last.
fn conflict<'a>(seen: &BTreeMap<&'a str, Span>, path: &str) -> Option<(&'a str, Span)> {
    for end in path.match_indices('.').map(|(i, _)| i).chain([path.len()]) {
        if let Some((&first, &span)) = seen.get_key_value(&path[..end]) {
            return Some((first, span));
        }
    }
    let prefix = format!("{path}.");
    seen.range::<str, _>((
        std::ops::Bound::Included(prefix.as_str()),
        std::ops::Bound::Unbounded,
    ))
    .next()
    .filter(|(first, _)| first.starts_with(&prefix))
    .map(|(&first, &span)| (first, span))
}
