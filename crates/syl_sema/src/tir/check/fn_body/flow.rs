use super::TypePhaseChecker;
use crate::hir::{HirBlock, HirBodyExpr, HirExprNode, HirMatchArm, HirStmt};
use crate::ir::mir::MirPattern;

fn match_is_exhaustive(arms: &[HirMatchArm]) -> bool {
    let mut has_true = false;
    let mut has_false = false;
    for arm in arms {
        match arm.pattern {
            MirPattern::Wildcard(_) | MirPattern::Ident(..) => return true,
            MirPattern::Bool(true, _) => has_true = true,
            MirPattern::Bool(false, _) => has_false = true,
            _ => {}
        }
    }
    has_true && has_false
}

impl TypePhaseChecker {
    pub(super) fn fn_tail_value(expr: &HirBodyExpr) -> &HirBodyExpr {
        match &expr.node {
            HirExprNode::Group(inner) => Self::fn_tail_value(inner),
            HirExprNode::Block(block) => block.tail.as_deref().map_or(expr, Self::fn_tail_value),
            _ => expr,
        }
    }

    pub(super) fn fn_arm_has_block(expr: &HirBodyExpr) -> bool {
        match &expr.node {
            HirExprNode::Group(inner) => Self::fn_arm_has_block(inner),
            HirExprNode::Block(_) => true,
            HirExprNode::Match { arms, .. } => {
                arms.iter().any(|arm| Self::fn_arm_has_block(&arm.value))
            }
            _ => false,
        }
    }

    pub(super) fn fn_expr_definitely_returns(expr: &HirBodyExpr) -> bool {
        match &expr.node {
            HirExprNode::Group(inner) => Self::fn_expr_definitely_returns(inner),
            HirExprNode::Block(block) => Self::fn_block_definitely_returns(block),
            HirExprNode::Match { arms, .. } => {
                match_is_exhaustive(arms)
                    && arms
                        .iter()
                        .all(|arm| Self::fn_expr_definitely_returns(&arm.value))
            }
            _ => false,
        }
    }

    fn fn_block_definitely_returns(block: &HirBlock) -> bool {
        block.stmts.iter().any(|stmt| match stmt {
            HirStmt::Return(..) => true,
            HirStmt::Expr(expr) => Self::fn_expr_definitely_returns(expr),
            HirStmt::ElabIf {
                then_block,
                else_block: Some(else_block),
                ..
            } => {
                Self::fn_block_definitely_returns(then_block)
                    && Self::fn_block_definitely_returns(else_block)
            }
            _ => false,
        }) || block
            .tail
            .as_deref()
            .is_some_and(Self::fn_expr_definitely_returns)
    }

    // An absent block value is known void, not an unresolved type. Keep this
    // separate from Unknown recovery so incomplete return paths are diagnosed.
    pub(super) fn fn_expr_has_void_tail_block(expr: &HirBodyExpr) -> bool {
        match &expr.node {
            HirExprNode::Group(inner) => Self::fn_expr_has_void_tail_block(inner),
            HirExprNode::Block(block) => {
                !Self::fn_block_definitely_returns(block)
                    && block
                        .tail
                        .as_deref()
                        .is_none_or(Self::fn_expr_has_void_tail_block)
            }
            HirExprNode::Match { arms, .. } => {
                !match_is_exhaustive(arms)
                    || arms
                        .iter()
                        .any(|arm| Self::fn_expr_has_void_tail_block(&arm.value))
            }
            _ => false,
        }
    }
}
