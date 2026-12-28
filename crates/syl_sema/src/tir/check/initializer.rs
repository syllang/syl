use crate::hir::view::HirDesignViewExt;
use crate::{
    CompileError, TirError,
    tir::{TypePhaseChecker, consts::TirConstEnv, extension_method::method_callee},
};
use syl_hir::{DefId, HirBodyExpr, HirExprNode, resolution::HirResolution};
use syl_syntax::{BinaryOp, UnaryOp};

impl TypePhaseChecker {
    // Visit every alternative, even when elaboration can select one immediately.
    pub(super) fn check_const_initializer(
        &mut self,
        expr: &HirBodyExpr,
        errors: &mut Vec<CompileError>,
    ) -> Result<(), CompileError> {
        let owner = self.current_owner()?;
        match &expr.node {
            HirExprNode::Block(block) => self.check_const_block(block, errors)?,
            // A hardware generator may initialize a let, never a constant.
            HirExprNode::Place { .. } | HirExprNode::For { .. } => {
                errors.push(CompileError::lowering_at(
                    TirError::InvalidElaborationExpression,
                    expr.span(),
                ));
            }
            HirExprNode::Match { expr: target, arms } => {
                self.check_const_initializer(target, errors)?;
                self.check_patterns(target, &self.infer_expr_type(owner, target), arms, errors);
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
            HirExprNode::Field { base, .. } => {
                self.check_const_initializer(base, errors)?;
                self.check_field_projection(expr, errors)?;
            }
            HirExprNode::CompileError { message: inner }
            | HirExprNode::GenericApp { callee: inner, .. }
            | HirExprNode::Unary { expr: inner, .. }
            | HirExprNode::Group(inner) => self.check_const_initializer(inner, errors)?,
            HirExprNode::Binary { left, right, .. }
            | HirExprNode::Range {
                start: left,
                end: right,
            }
            | HirExprNode::Index {
                base: left,
                index: right,
            } => {
                self.check_const_initializer(left, errors)?;
                self.check_const_initializer(right, errors)?;
            }
            HirExprNode::Aggregate { ty, fields } => {
                let base = self.type_from_mir_type_ref(owner, ty)?;
                let hir = self.hir.clone();
                let declared =
                    Self::check_aggregate_literal(&hir, &base, fields, expr.span(), errors);
                for field in fields {
                    self.check_const_initializer(&field.value, errors)?;
                    if let Some(ty) = declared
                        .get(field.name.as_str())
                        .and_then(|ty| self.field_type_from_decl(&base, ty))
                    {
                        Self::record_recoverable(
                            errors,
                            self.check_hardware_type(&ty, &field.value),
                        );
                    }
                }
            }
            HirExprNode::Call { callee, args } => {
                // An argument block may declare locals used by its tail value.
                // Check it first, then validate the complete call signature.
                let before = errors.len();
                // In a.b.method(), only a.b is a value projection.
                if let Some((receiver, _)) = method_callee(callee) {
                    self.check_const_initializer(receiver, errors)?;
                    Self::record_recoverable(
                        errors,
                        self.checked_extension_method_call(owner, callee),
                    );
                } else {
                    self.check_const_initializer(callee, errors)?;
                }
                for arg in args {
                    self.check_const_initializer(&arg.value, errors)?;
                }
                if errors.len() == before {
                    if let Some(result) = self.bit_call(owner, callee, args) {
                        Self::record_recoverable(errors, result);
                    }
                    Self::record_recoverable(errors, self.check_call_types(callee, args));
                    if self.fn_expr_is_void(expr) {
                        errors.push(CompileError::lowering_at(
                            TirError::TypeMismatch {
                                expected: "a constant value".into(),
                                actual: "void".into(),
                            },
                            expr.span(),
                        ));
                    }
                }
            }
            _ => {}
        }
        Ok(())
    }

    // A failed constant fold may just mean a parameter is still symbolic.
    // Reject unrepresentable operations only on a selected default's path.
    pub(in crate::tir) fn check_default_arithmetic(
        &self,
        expr: &HirBodyExpr,
        env: &TirConstEnv,
        natural: bool,
    ) -> Result<(), CompileError> {
        self.check_static_expansion(expr, natural)?;
        self.check_default_path(expr, env, natural)
    }

    fn check_default_path(
        &self,
        expr: &HirBodyExpr,
        env: &TirConstEnv,
        natural: bool,
    ) -> Result<(), CompileError> {
        use HirExprNode as E;
        use syl_hir::MirPattern;
        let visit = |expr: &HirBodyExpr| self.check_default_path(expr, env, natural);
        let invalid = |actual: String| {
            CompileError::lowering_at(
                TirError::TypeMismatch {
                    expected: "representable natural default".into(),
                    actual,
                },
                expr.span(),
            )
        };
        match &expr.node {
            E::Int(n) if natural && *n > u128::from(u64::MAX) => {
                return Err(invalid(n.to_string()));
            }
            E::Unary {
                op: UnaryOp::Neg,
                expr: operand,
            } if natural => {
                visit(operand)?;
                if env.const_nat_value(operand, self) != Some(0) {
                    return Err(invalid("negative natural value".into()));
                }
            }
            E::Binary { op, left, right } => {
                visit(left)?;
                // Const evaluation short-circuits boolean operators. Defer
                // an unknown condition until its arguments have been bound.
                if matches!(op, BinaryOp::AndAnd | BinaryOp::OrOr)
                    && env.const_bool_value(left, self) != Some(*op == BinaryOp::AndAnd)
                {
                    return Ok(());
                }
                visit(right)?;
                if matches!(op, BinaryOp::Div | BinaryOp::Rem)
                    && env.const_nat_value(right, self) == Some(0)
                {
                    return Err(CompileError::lowering_at(
                        crate::ConstEvalError::InvalidConstBinaryExpression,
                        right.span(),
                    ));
                }
                // A checked shift count alone cannot detect lost high bits.
                // Subtraction on nat values saturates at zero.
                if natural
                    && matches!(op, BinaryOp::Add | BinaryOp::Mul | BinaryOp::Shl)
                    && let Some(a) = env.const_nat_value(left, self)
                    && let Some(b) = env.const_nat_value(right, self)
                    && syl_hir::MirBinaryOp::from(*op).eval_nat(a, b).is_none()
                {
                    return Err(invalid(format!("{a} {} {b}", <&'static str>::from(*op))));
                }
            }
            E::Group(inner) | E::Unary { expr: inner, .. } | E::Field { base: inner, .. } => {
                visit(inner)?
            }
            E::Call { callee, args } => {
                // Casts can take signed literals. Other function parameters
                // are checked against their own declarations.
                let math = natural
                    && self
                        .expr_name(callee)
                        .as_deref()
                        .and_then(syl_hir::math::NatBuiltin::resolve)
                        .is_some();
                for arg in args {
                    self.check_default_path(&arg.value, env, math)?;
                }
            }
            E::Select { arms, .. } => {
                let mut fallback = None;
                for arm in arms {
                    if matches!(&arm.pattern.node, E::Ident(name) if name == "default") {
                        fallback = Some(&arm.value);
                        continue;
                    }
                    self.check_default_path(&arm.pattern, env, false)?;
                    let selected = env.const_bool_value(&arm.pattern, self).or_else(|| {
                        env.const_nat_value(&arm.pattern, self)
                            .map(|value| value != 0)
                    });
                    match selected {
                        Some(true) => return visit(&arm.value),
                        Some(false) => {}
                        None => return Ok(()),
                    }
                }
                if let Some(value) = fallback {
                    visit(value)?;
                }
            }
            E::Match { expr: target, arms } => {
                self.check_default_path(target, env, false)?;
                for arm in arms {
                    let matched = match &arm.pattern {
                        MirPattern::Int(n, _) => env.const_nat_value(target, self).map(|v| v == *n),
                        MirPattern::Bool(b, _) => {
                            env.const_bool_value(target, self).map(|v| v == *b)
                        }
                        MirPattern::Wildcard(_) => Some(true),
                        _ => None,
                    };
                    match matched {
                        Some(true) => return visit(&arm.value),
                        Some(false) => {}
                        None => return Ok(()),
                    }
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
                    // A named natural has already crossed the constant boundary.
                    // Evaluate its initializer in that domain (including each
                    // saturating subtraction), then resume signed literal folding
                    // in the surrounding hardware expression.
                    if item
                        .ty
                        .as_ref()
                        .is_none_or(|ty| ty.path_name() == Some("nat"))
                        && let Some(value) = self.nat_value(id, &item.value)
                    {
                        return Ok(Some(i128::from(value)));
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
