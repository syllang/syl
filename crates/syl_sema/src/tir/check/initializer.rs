use crate::hir::view::HirDesignViewExt;
use crate::{
    CompileError, TirError,
    tir::{TypePhaseChecker, consts::TirConstEnv},
};
use syl_hir::{DefId, HirBodyExpr, HirExprNode, resolution::HirResolution};
use syl_syntax::{BinaryOp, UnaryOp};

impl TypePhaseChecker {
    // Visit every alternative, even when elaboration can select one immediately.
    pub(super) fn check_const_initializer(
        &self,
        expr: &HirBodyExpr,
        errors: &mut Vec<CompileError>,
    ) -> Result<(), CompileError> {
        let owner = self.current_owner()?;
        match &expr.node {
            HirExprNode::Match { expr: target, arms } => {
                self.check_patterns(target, &self.infer_expr_type(owner, target), arms, errors);
                self.check_const_initializer(target, errors)?;
                for arm in arms {
                    self.check_const_initializer(&arm.value, errors)?;
                }
                self.check_branch_types(arms.iter().map(|a| &a.value), errors);
            }
            HirExprNode::Select { arms, .. } => {
                for arm in arms {
                    self.check_const_initializer(&arm.pattern, errors)?;
                    self.check_const_initializer(&arm.value, errors)?;
                }
                self.check_branch_types(arms.iter().map(|a| &a.value), errors);
            }
            HirExprNode::Field { base: inner, .. }
            | HirExprNode::Unary { expr: inner, .. }
            | HirExprNode::Group(inner) => self.check_const_initializer(inner, errors)?,
            HirExprNode::Binary { left, right, .. }
            | HirExprNode::Index {
                base: left,
                index: right,
            } => {
                self.check_const_initializer(left, errors)?;
                self.check_const_initializer(right, errors)?;
            }
            HirExprNode::Aggregate { ty, fields } => {
                let base = self.type_from_mir_type_ref(owner, ty)?;
                for field in fields {
                    if let Some(ty) = self.field_type_for(&base, &field.name) {
                        Self::record_recoverable(
                            errors,
                            self.check_hardware_type(&ty, &field.value),
                        );
                    }
                    self.check_const_initializer(&field.value, errors)?;
                }
            }
            HirExprNode::Call { callee, args } => {
                if let Some(result) = self.bit_call(owner, callee, args) {
                    Self::record_recoverable(errors, result);
                }
                Self::record_recoverable(errors, self.check_call_types(callee, args));
                for arg in args {
                    self.check_const_initializer(&arg.value, errors)?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    pub(super) fn hardware_integer(
        &self,
        expr: &HirBodyExpr,
    ) -> Result<Option<i128>, CompileError> {
        self.fold_integer(self.current_owner()?, expr, 0)
    }

    // None represents a symbolic operand. Overflow and invalid arithmetic
    // on known operands are errors, never deferred integer conversions.
    fn fold_integer(
        &self,
        owner: DefId,
        expr: &HirBodyExpr,
        depth: usize,
    ) -> Result<Option<i128>, CompileError> {
        let invalid =
            || CompileError::lowering_at(TirError::InvalidElaborationExpression, expr.span());
        let eval = |e: &HirBodyExpr| self.fold_integer(owner, e, depth);
        let n = match &expr.node {
            HirExprNode::Int(n) => i128::try_from(*n).map_err(|_| invalid())?,
            HirExprNode::Group(inner) => return eval(inner),
            HirExprNode::Ident(_) => match self.hir.expr_resolution(owner, expr)? {
                Some(HirResolution::Local(id)) => {
                    return Ok(self.local_nats.get(&id).copied().map(i128::from));
                }
                Some(HirResolution::Def(id)) => {
                    let Some(item) = self.hir.consts().get(&id) else {
                        return Ok(None);
                    };
                    if depth >= self.hir.consts().len() {
                        return Ok(None);
                    }
                    return self.fold_integer(id, &item.value, depth + 1);
                }
                _ => return Ok(None),
            },
            HirExprNode::Unary {
                op: UnaryOp::Neg,
                expr,
            } => {
                if matches!(expr.node,HirExprNode::Int(n) if n==1u128<<127) {
                    return Ok(Some(i128::MIN));
                }
                let Some(n) = eval(expr)? else {
                    return Ok(None);
                };
                n.checked_neg().ok_or_else(invalid)?
            }
            HirExprNode::Binary { op, left, right } => {
                let (Some(a), Some(b)) = (eval(left)?, eval(right)?) else {
                    return Ok(None);
                };
                match op {
                    BinaryOp::Add => a.checked_add(b),
                    BinaryOp::Sub => a.checked_sub(b),
                    BinaryOp::Mul => a.checked_mul(b),
                    BinaryOp::Div => a.checked_div(b),
                    BinaryOp::Rem => a.checked_rem(b),
                    BinaryOp::AndWord => Some(a & b),
                    BinaryOp::OrWord => Some(a | b),
                    BinaryOp::XorWord => Some(a ^ b),
                    BinaryOp::Shr | BinaryOp::AShr if b >= 0 => Some(a >> b.min(127)),
                    BinaryOp::Shl => u32::try_from(b)
                        .ok()
                        .and_then(|s| 1_i128.checked_shl(s))
                        .and_then(|factor| a.checked_mul(factor)),
                    _ => return Ok(None),
                }
                .ok_or_else(invalid)?
            }
            _ => {
                return Ok(TirConstEnv::from_generics(owner, &[], self)
                    .const_nat_value(expr, self)
                    .map(i128::from));
            }
        };
        Ok(Some(n))
    }
}
