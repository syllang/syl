use super::{ConstExpr, ConstValue, ExprLowerer, HirBodyExpr, HirExprNode};
use crate::tir::ScalarDomain;
use syl_hir::{MirPattern, MirSelectMode};

impl ExprLowerer<'_> {
    // Only an initializer has a known caller environment. Function bodies
    // still require ordinary control flow, not a guess at their arguments.
    pub(super) fn lower_selected_arm(&mut self, expr: &HirBodyExpr) -> Option<ConstExpr> {
        let evaluate = self.guards?;
        let arm = match &expr.node {
            HirExprNode::Match { expr, arms } => {
                let target = evaluate(&self.lower_expr(expr))?;
                let mut selected = None;
                for arm in arms {
                    let matched = match (&arm.pattern, &target) {
                        (MirPattern::Bool(b, _), ConstValue::Bool(value)) => b == value,
                        (MirPattern::Int(n, _), ConstValue::Nat(value)) => n == value,
                        (pattern, ConstValue::Word(value)) => value.matches_pattern(pattern)?,
                        (MirPattern::NegativeInt(n, _), ConstValue::Nat(value)) => {
                            let ty = self.ctx.expr_type(self.owner, expr)?;
                            ScalarDomain::negative_pattern(ty, *n)? == *value
                        }
                        (MirPattern::Wildcard(_), _) => true,
                        _ => return None,
                    };
                    if matched {
                        selected = Some(&arm.value);
                        break;
                    }
                }
                selected?
            }
            HirExprNode::Select { mode, arms } => {
                let fallback = arms.iter().rfind(|arm| {
                    matches!(&arm.pattern.node, HirExprNode::Ident(name) if name == "default")
                })?;
                let mut selected = None;
                for arm in arms {
                    if matches!(&arm.pattern.node, HirExprNode::Ident(name) if name == "default") {
                        continue;
                    }
                    let matched = match evaluate(&self.lower_expr(&arm.pattern))? {
                        ConstValue::Bool(value) => value,
                        ConstValue::Nat(value) => value != 0,
                        ConstValue::Word(value) => !value.is_zero(),
                        _ => return None,
                    };
                    if matched {
                        // A unique select must retain its overlap check.
                        if selected.is_some() {
                            return None;
                        }
                        selected = Some(&arm.value);
                        if *mode == MirSelectMode::Priority {
                            break;
                        }
                    }
                }
                selected.unwrap_or(&fallback.value)
            }
            _ => return None,
        };
        let value = self.lower_expr(arm);
        // A chosen identifier has its own domain. In particular a natural
        // initializer must saturate before the enclosing hardware conversion.
        let mut name = arm;
        while let HirExprNode::Group(inner) = &name.node {
            name = inner;
        }
        let value = if matches!(name.node, HirExprNode::Ident(_)) {
            match evaluate(&value)? {
                ConstValue::Nat(n) => ConstExpr::nat(n, arm.span()),
                ConstValue::Bool(b) => ConstExpr::bool_value(b, arm.span()),
                ConstValue::Word(word) => ConstExpr::word(word, arm.span()),
                ConstValue::Unknown(_) | ConstValue::Struct(_) => value,
            }
        } else {
            value
        };
        Some(value.with_origin(expr.id()))
    }
}
