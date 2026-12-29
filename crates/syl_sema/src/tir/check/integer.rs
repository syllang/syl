use crate::hir::view::HirDesignViewExt;
use crate::{
    CompileError, TirError,
    ir::const_mir::{Integer, WordBudget},
    tir::{TirType, TypePhaseChecker, consts::TirConstEnv},
};
use num_bigint::Sign;
use syl_hir::{DefId, HirBodyExpr, HirExprNode, resolution::HirResolution};
use syl_syntax::UnaryOp;

impl TypePhaseChecker {
    pub(super) fn check_integer_range(
        &self,
        ty: &TirType,
        expr: &HirBodyExpr,
    ) -> Result<bool, CompileError> {
        let Some(width @ 65..) = self.hardware_width(ty) else {
            let Some(n) = self.hardware_integer(expr)? else {
                return Ok(false);
            };
            self.check_range(ty, n, expr.span())?;
            return Ok(true);
        };
        let Some(n) = self.fold_integer(
            self.current_owner()?,
            expr,
            true,
            &mut WordBudget::default(),
        )?
        else {
            return Ok(false);
        };
        let n = n.into_big();
        if let Ok(small) = i128::try_from(&n) {
            self.check_range(ty, small, expr.span())?;
            return Ok(true);
        }
        let signed = matches!(ty, TirType::SInt { .. });
        // For negative n, the required bits excluding the sign are the
        // magnitude bits of !n. This admits -2^(width-1) but not +2^(width-1).
        let required = match (n.sign(), signed) {
            (Sign::Minus, false) => None,
            (Sign::Minus, true) => Some((!n).bits() + 1),
            _ => Some(n.bits() + u64::from(signed)),
        };
        if required.is_none_or(|bits| bits > width) {
            return Err(CompileError::lowering_at(
                TirError::WideLiteralOutOfRange {
                    reason: match required {
                        Some(bits) => format!("requires {bits} bits"),
                        None => "unsigned vectors cannot represent negative values".into(),
                    },
                    ty: ty.label(),
                },
                expr.span(),
            ));
        }
        Ok(true)
    }

    pub(super) fn hardware_integer(
        &self,
        expr: &HirBodyExpr,
    ) -> Result<Option<i128>, CompileError> {
        match self.fold_integer(
            self.current_owner()?,
            expr,
            false,
            &mut WordBudget::default(),
        )? {
            Some(Integer::Inline(n)) => Ok(Some(n)),
            Some(Integer::Wide(n)) => i128::try_from(&n).map(Some).map_err(|_| {
                CompileError::lowering_at(TirError::InvalidElaborationExpression, expr.span())
            }),
            None => Ok(None),
        }
    }

    // None represents a symbolic operand. Overflow and invalid arithmetic
    // on known operands are errors, never deferred integer conversions.
    fn fold_integer(
        &self,
        owner: DefId,
        expr: &HirBodyExpr,
        wide: bool,
        budget: &mut WordBudget,
    ) -> Result<Option<Integer>, CompileError> {
        let invalid =
            || CompileError::lowering_at(TirError::InvalidElaborationExpression, expr.span());
        let mut eval = |e: &HirBodyExpr| self.fold_integer(owner, e, wide, budget);
        let from_nat = |n: u64| Integer::literal(n.into(), wide);
        let n = match &expr.node {
            HirExprNode::Int(n) if !wide && *n > i128::MAX as u128 => return Err(invalid()),
            HirExprNode::Int(n) => Integer::literal(*n, wide),
            HirExprNode::Group(inner) => return eval(inner),
            HirExprNode::Ident(_) => match self.hir.expr_resolution(owner, expr)? {
                Some(HirResolution::Local(id)) => {
                    return Ok(self.local_nats.get(&id).copied().map(from_nat));
                }
                Some(HirResolution::Def(id)) => {
                    let Some(item) = self.hir.consts().get(&id) else {
                        return Ok(None);
                    };
                    // A declaration checks its initializer in the natural
                    // domain. Only the surrounding hardware expression uses
                    // signed literal folding.
                    if item
                        .ty
                        .as_ref()
                        .is_some_and(|ty| ty.path_name() != Some("nat"))
                    {
                        return Ok(None);
                    }
                    return Ok(self.nat_value(id, &item.value).map(from_nat));
                }
                _ => return Ok(None),
            },
            HirExprNode::Unary {
                op: UnaryOp::Neg,
                expr,
            } => {
                if !wide && matches!(expr.node,HirExprNode::Int(n) if n==1u128<<127) {
                    return Ok(Some(Integer::Inline(i128::MIN)));
                }
                let Some(n) = eval(expr)? else {
                    return Ok(None);
                };
                n.negate(expr.span()).map_err(|_| invalid())?
            }
            HirExprNode::Binary { op, left, right } => {
                let (Some(a), Some(b)) = (eval(left)?, eval(right)?) else {
                    return Ok(None);
                };
                return budget.binary((*op).into(), (a, b), None, expr.span());
            }
            _ => {
                let value = self.nat_value(owner, expr);
                if value.is_none() && matches!(expr.node, HirExprNode::Call { .. }) {
                    let env =
                        TirConstEnv::from_generics(owner, self.signature_generics(owner), self);
                    env.check_natural_call(expr, self)?;
                }
                return Ok(value.map(from_nat));
            }
        };
        Ok(Some(n))
    }
}
