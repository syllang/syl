use super::{HirBodyExpr, HirExprNode, HirResolution, TirConstEnv, TypePhaseChecker};
use crate::{CompileError, ConstEvalError, TirError, tir::ScalarDomain};
use std::collections::BTreeSet;
use syl_hir::{DefId, LocalId, MirSelectMode};
use syl_span::Span;
use syl_syntax::BinaryOp;

// Hardware may represent an unknown value. An evaluated constant function
// argument must instead have one unambiguous value. Preserve the cause while
// tracing aliases so the diagnostic can identify both the call and the fault.
#[derive(Clone, Copy)]
pub(super) enum WordFailure {
    Overlap(Span),
    ZeroDivisor(Span),
}

impl WordFailure {
    fn diagnostic(self, argument: Span) -> CompileError {
        match self {
            Self::Overlap(span) => CompileError::lowering_with_related(
                TirError::TypeMismatch {
                    expected: "one value for a constant function argument".into(),
                    actual: "overlapping guards in select unique".into(),
                },
                argument,
                [(span, "this guard is also true".into())],
            ),
            Self::ZeroDivisor(span) => {
                let direct = argument.source == span.source
                    && argument.start <= span.start
                    && argument.end >= span.end;
                let (primary, related, reason) = if direct {
                    (span, argument, "this function argument divides by zero")
                } else {
                    (argument, span, "the divisor of this argument is zero")
                };
                CompileError::lowering_with_related(
                    ConstEvalError::InvalidConstBinaryExpression,
                    primary,
                    [(related, reason.into())],
                )
            }
        }
    }
}

impl TirConstEnv {
    pub(in crate::tir) fn record_word(
        &mut self,
        id: LocalId,
        value: &HirBodyExpr,
        checker: &TypePhaseChecker,
    ) -> Result<(), CompileError> {
        if let Some(bits) = self.word_value(value, checker)? {
            self.words.insert(id, bits);
        } else if let Ok(Some(failure)) =
            self.selected_failure(value, checker, true, &mut BTreeSet::new())
        {
            self.unavailable_words.insert(id, failure);
        }
        Ok(())
    }

    pub(in crate::tir) fn check_constant_arguments(
        &self,
        expr: &HirBodyExpr,
        checker: &TypePhaseChecker,
    ) -> Result<(), CompileError> {
        if !checker.hir.fns().is_empty() {
            self.selected_failure(expr, checker, false, &mut BTreeSet::new())?;
        }
        Ok(())
    }

    // Follow names only when tracing the value of an argument or a local
    // word. Check calls in a named initializer at its declaration, once.
    fn selected_failure(
        &self,
        expr: &HirBodyExpr,
        checker: &TypePhaseChecker,
        trace_value: bool,
        seen: &mut BTreeSet<DefId>,
    ) -> Result<Option<WordFailure>, CompileError> {
        let mut visit =
            |inner: &HirBodyExpr| self.selected_failure(inner, checker, trace_value, seen);
        match &expr.node {
            HirExprNode::Group(inner) | HirExprNode::Unary { expr: inner, .. } => visit(inner),
            HirExprNode::Binary { op, left, right } => {
                if let Some(failure) = visit(left)? {
                    return Ok(Some(failure));
                }
                if matches!(op, BinaryOp::AndAnd | BinaryOp::OrOr)
                    && self.const_bool_value(left, checker) != Some(*op == BinaryOp::AndAnd)
                {
                    return Ok(None);
                }
                if let Some(failure) = visit(right)? {
                    return Ok(Some(failure));
                }
                if trace_value
                    && matches!(op, BinaryOp::Div | BinaryOp::Rem)
                    && [left, right].iter().any(|arg| {
                        ScalarDomain::of(&checker.infer_expr_type(self.owner, arg)).is_some()
                    })
                    && self.condition_bit(right, checker) == Some(false)
                    && self.condition_bit(left, checker).is_some()
                {
                    return Ok(Some(WordFailure::ZeroDivisor(right.span())));
                }
                Ok(None)
            }
            HirExprNode::Call { callee, args } if self.fn_item(callee, checker).is_some() => {
                for arg in args {
                    if let Some(failure) = self.selected_failure(&arg.value, checker, true, seen)? {
                        return Err(failure.diagnostic(arg.value.span()));
                    }
                }
                Ok(None)
            }
            HirExprNode::Call { args, .. } => {
                for arg in args {
                    if let Some(failure) = visit(&arg.value)? {
                        return Ok(Some(failure));
                    }
                }
                Ok(None)
            }
            HirExprNode::Ident(_) if trace_value => {
                Ok(match checker.hir.expr_resolutions().get(&expr.id()) {
                    Some(HirResolution::Local(id)) => self.unavailable_words.get(id).copied(),
                    Some(HirResolution::Def(def)) if seen.insert(*def) => {
                        self.follow_const(expr, checker, |env, item| {
                            env.selected_failure(&item.value, checker, true, seen)
                                .ok()
                                .flatten()
                        })
                    }
                    _ => None,
                })
            }
            HirExprNode::Match { expr: target, arms } => {
                if let Some(failure) = visit(target)? {
                    return Ok(Some(failure));
                }
                if self.const_bool_value(target, checker).is_none()
                    && self.condition_bit(target, checker).is_none()
                {
                    return Ok(None);
                }
                if let Some(arm) = self.selected_match_value(target, arms, checker) {
                    return visit(arm);
                }
                Ok(None)
            }
            HirExprNode::Select { mode, arms } => {
                let mut selected = None;
                let mut fallback = None;
                let mut conflict = None;
                for arm in arms {
                    if matches!(&arm.pattern.node, HirExprNode::Ident(name) if name == "default") {
                        fallback = Some(&arm.value);
                        continue;
                    }
                    if let Some(failure) = visit(&arm.pattern)? {
                        return Ok(Some(failure));
                    }
                    let Some(active) = self
                        .const_bool_value(&arm.pattern, checker)
                        .or_else(|| self.condition_bit(&arm.pattern, checker))
                    else {
                        return Ok(None);
                    };
                    if active {
                        if selected.replace(&arm.value).is_some() {
                            conflict = Some(arm.pattern.span());
                        }
                        if *mode == MirSelectMode::Priority {
                            break;
                        }
                    }
                }
                if conflict.is_some() {
                    return Ok(conflict.filter(|_| trace_value).map(WordFailure::Overlap));
                }
                if let Some(arm) = selected.or(fallback) {
                    return visit(arm);
                }
                Ok(None)
            }
            _ => Ok(None),
        }
    }
}
