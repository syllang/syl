//! Bound the cost of lowering one static expression. In contrast to a
//! chain of named parameters, its nested muxes have no shared local names.
use crate::{CompileError, ConstEvalError, ir::const_mir::STEP_LIMIT, tir::TypePhaseChecker};
use syl_hir::{HirBodyExpr, HirExprNode as E};
use syl_syntax::BinaryOp;

impl TypePhaseChecker {
    pub(super) fn check_static_expansion(
        &self,
        expr: &HirBodyExpr,
        natural: bool,
    ) -> Result<(), CompileError> {
        let mut remaining = STEP_LIMIT;
        let mut pending = vec![(expr, 1usize)];
        while let Some((node, copies)) = pending.pop() {
            remaining = remaining.checked_sub(copies).ok_or_else(|| {
                CompileError::lowering_at(
                    ConstEvalError::StepLimitExceeded { limit: STEP_LIMIT },
                    expr.span(),
                )
            })?;
            match &node.node {
                E::Group(inner) | E::Unary { expr: inner, .. } | E::Field { base: inner, .. } => {
                    pending.push((inner, copies));
                }
                E::Binary {
                    op: BinaryOp::Sub,
                    left,
                    right,
                } if natural => {
                    // max(a,b)-b has two uses of a and three uses of b.
                    pending.push((left, 2 * copies));
                    pending.push((right, 3 * copies));
                }
                E::Binary { left, right, .. } => {
                    pending.push((left, copies));
                    pending.push((right, copies));
                }
                E::Call { callee, args } => {
                    // A min/max uses each operand in the comparison and result.
                    let n = if matches!(self.expr_name(callee).as_deref(), Some("min" | "max")) {
                        2
                    } else {
                        1
                    };
                    pending.extend(args.iter().map(|arg| (&arg.value, copies * n)));
                }
                E::Select { arms, .. } => {
                    for arm in arms {
                        pending.push((&arm.pattern, copies));
                        pending.push((&arm.value, copies));
                    }
                }
                E::Match { expr: target, arms } => {
                    pending.push((target, copies));
                    pending.extend(arms.iter().map(|arm| (&arm.value, copies)));
                }
                _ => {}
            }
        }
        Ok(())
    }
}
