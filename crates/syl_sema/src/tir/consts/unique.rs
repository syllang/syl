use super::{HirBodyExpr, HirExprNode, HirResolution, TirConstEnv, TypePhaseChecker};
use crate::{CompileError, TirError};
use std::collections::BTreeSet;
use syl_hir::{DefId, LocalId, MirSelectMode};
use syl_span::Span;
use syl_syntax::BinaryOp;

impl TirConstEnv {
    pub(in crate::tir) fn record_word(
        &mut self,
        id: LocalId,
        value: &HirBodyExpr,
        checker: &TypePhaseChecker,
    ) -> Result<(), CompileError> {
        if let Some(bits) = self.word_value(value, checker)? {
            self.words.insert(id, bits);
        } else if let Ok(Some(span)) =
            self.selected_overlap(value, checker, true, &mut BTreeSet::new())
        {
            self.overlapping_words.insert(id, span);
        }
        Ok(())
    }

    // A unique select is valid hardware even if its runtime check can
    // fail. A constant function, however, needs one unambiguous argument.
    pub(in crate::tir) fn check_unique_arguments(
        &self,
        expr: &HirBodyExpr,
        checker: &TypePhaseChecker,
    ) -> Result<(), CompileError> {
        if !checker.hir.fns().is_empty() {
            self.selected_overlap(expr, checker, false, &mut BTreeSet::new())?;
        }
        Ok(())
    }

    // Follow names only when tracing the value of an argument or a local
    // word. Check calls in a named initializer at its declaration, once.
    fn selected_overlap(
        &self,
        expr: &HirBodyExpr,
        checker: &TypePhaseChecker,
        trace_value: bool,
        seen: &mut BTreeSet<DefId>,
    ) -> Result<Option<Span>, CompileError> {
        let mut visit =
            |inner: &HirBodyExpr| self.selected_overlap(inner, checker, trace_value, seen);
        match &expr.node {
            HirExprNode::Group(inner) | HirExprNode::Unary { expr: inner, .. } => visit(inner),
            HirExprNode::Binary { op, left, right } => {
                if let Some(span) = visit(left)? {
                    return Ok(Some(span));
                }
                if matches!(op, BinaryOp::AndAnd | BinaryOp::OrOr)
                    && self.const_bool_value(left, checker) != Some(*op == BinaryOp::AndAnd)
                {
                    return Ok(None);
                }
                visit(right)
            }
            HirExprNode::Call { callee, args } if self.fn_item(callee, checker).is_some() => {
                for arg in args {
                    if let Some(span) = self.selected_overlap(&arg.value, checker, true, seen)? {
                        return Err(CompileError::lowering_with_related(
                            TirError::TypeMismatch {
                                expected: "one value for a constant function argument".into(),
                                actual: "overlapping guards in select unique".into(),
                            },
                            arg.value.span(),
                            [(span, "this guard is also true".into())],
                        ));
                    }
                }
                Ok(None)
            }
            HirExprNode::Ident(_) if trace_value => {
                Ok(match checker.hir.expr_resolutions().get(&expr.id()) {
                    Some(HirResolution::Local(id)) => self.overlapping_words.get(id).copied(),
                    Some(HirResolution::Def(def)) if seen.insert(*def) => {
                        self.follow_const(expr, checker, |env, item| {
                            env.selected_overlap(&item.value, checker, true, seen)
                                .ok()
                                .flatten()
                        })
                    }
                    _ => None,
                })
            }
            HirExprNode::Match { expr: target, arms } => {
                if let Some(span) = visit(target)? {
                    return Ok(Some(span));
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
                    if let Some(span) = visit(&arm.pattern)? {
                        return Ok(Some(span));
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
                    return Ok(conflict.filter(|_| trace_value));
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
