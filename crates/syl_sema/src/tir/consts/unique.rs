use super::{HirBodyExpr, HirExprNode, HirResolution, TirConstEnv, TypePhaseChecker};
use crate::{CompileError, TirError};
use syl_hir::{LocalId, MirSelectMode};
use syl_span::Span;

impl TirConstEnv {
    pub(in crate::tir) fn record_word(
        &mut self,
        id: LocalId,
        value: &HirBodyExpr,
        checker: &TypePhaseChecker,
    ) {
        if let Some(bits) = self.word_bits(value, checker) {
            self.words.insert(id, bits);
        } else if let Some(span) = self.unique_overlap(value, checker) {
            self.overlapping_words.insert(id, span);
        }
    }

    // A unique select is valid hardware even if its runtime check can
    // fail. A constant function, however, needs one unambiguous argument.
    pub(in crate::tir) fn check_unique_arguments(
        &self,
        expr: &HirBodyExpr,
        checker: &TypePhaseChecker,
    ) -> Result<(), CompileError> {
        match &expr.node {
            HirExprNode::Group(inner) | HirExprNode::Unary { expr: inner, .. } => {
                self.check_unique_arguments(inner, checker)?;
            }
            HirExprNode::Call { callee, args } if self.fn_item(callee, checker).is_some() => {
                for arg in args {
                    if let Some(span) = self.unique_overlap(&arg.value, checker) {
                        return Err(CompileError::lowering_with_related(
                            TirError::TypeMismatch {
                                expected: "one value for a constant function argument".into(),
                                actual: "overlapping guards in select unique".into(),
                            },
                            arg.value.span(),
                            [(span, "this guard is also true".into())],
                        ));
                    }
                    self.check_unique_arguments(&arg.value, checker)?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn unique_overlap(&self, expr: &HirBodyExpr, checker: &TypePhaseChecker) -> Option<Span> {
        match &expr.node {
            HirExprNode::Group(inner) => self.unique_overlap(inner, checker),
            HirExprNode::Ident(_) => match checker.hir.expr_resolutions().get(&expr.id()) {
                Some(HirResolution::Local(id)) => self.overlapping_words.get(id).copied(),
                Some(HirResolution::Def(_)) => self.follow_const(expr, checker, |env, item| {
                    env.unique_overlap(&item.value, checker)
                }),
                _ => None,
            },
            HirExprNode::Select {
                mode: MirSelectMode::Unique,
                arms,
            } => {
                let mut found = false;
                let mut conflict = None;
                for arm in arms {
                    if matches!(&arm.pattern.node, HirExprNode::Ident(name) if name == "default") {
                        continue;
                    }
                    // Defer the whole check if any guard is symbolic.
                    if self
                        .const_bool_value(&arm.pattern, checker)
                        .or_else(|| self.condition_number(&arm.pattern, checker).map(|v| v != 0))?
                    {
                        if found {
                            conflict = Some(arm.pattern.span());
                        }
                        found = true;
                    }
                }
                conflict
            }
            _ => None,
        }
    }
}
