use crate::hir::view::HirDesignViewExt;
use crate::{
    CompileError, TirError,
    tir::{TypePhaseChecker, consts::TirConstEnv, extension_method::method_callee},
};
use syl_hir::{DefId, HirBodyExpr, HirExprNode, resolution::HirResolution};
use syl_syntax::{BinaryOp, UnaryOp};

impl TypePhaseChecker {
    // The backend can lower match/select arms independently. Preserve the
    // result's arithmetic domain on each arm without typing its operands.
    pub(super) fn record_const_type(
        &mut self,
        expr: &HirBodyExpr,
        ty: &crate::tir::TirType,
    ) -> Result<(), CompileError> {
        self.record_expr_type(expr, ty.clone())?;
        if crate::tir::ScalarDomain::of(ty).is_none() {
            return Ok(());
        }
        match &expr.node {
            HirExprNode::Group(inner) => self.record_const_type(inner, ty),
            HirExprNode::Match { arms, .. } => arms
                .iter()
                .try_for_each(|arm| self.record_const_type(&arm.value, ty)),
            HirExprNode::Select { arms, .. } => arms
                .iter()
                .try_for_each(|arm| self.record_const_type(&arm.value, ty)),
            _ => Ok(()),
        }
    }

    // Visit every alternative, even when elaboration can select one immediately.
    // Callers can still record a declaration's type after an error, but should
    // not try to evaluate a value whose arguments failed validation.
    pub(super) fn check_const_initializer(
        &mut self,
        expr: &HirBodyExpr,
        errors: &mut Vec<CompileError>,
    ) -> Result<bool, CompileError> {
        let owner = self.current_owner()?;
        let before = errors.len();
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
                let key_ty = self.infer_expr_type(owner, target);
                if crate::tir::ScalarDomain::of(&key_ty).is_some() {
                    self.record_const_type(target, &key_ty)?;
                }
                self.check_patterns(target, &key_ty, arms, errors);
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
            | HirExprNode::Group(inner) => {
                self.check_const_initializer(inner, errors)?;
            }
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
        Ok(errors.len() == before)
    }

    pub(in crate::tir) fn check_default_arithmetic(
        &self,
        expr: &HirBodyExpr,
        env: &TirConstEnv,
        natural: bool,
    ) -> Result<(), CompileError> {
        self.check_static_expansion(expr, natural)?;
        self.check_static_path(expr, env, natural, "representable natural default")
    }

    pub(in crate::tir) fn check_natural_value(
        &self,
        expr: &HirBodyExpr,
        env: &TirConstEnv,
    ) -> Result<(), CompileError> {
        self.check_static_path(expr, env, true, "a 64-bit nat")
    }

    pub(super) fn check_natural_argument(&self, value: &HirBodyExpr) -> Result<(), CompileError> {
        let owner = self.current_owner()?;
        // A caller's generic defaults can be overridden. Check concrete
        // arguments here and leave symbolic arithmetic for specialization.
        let env = TirConstEnv::from_generics(owner, self.signature_generics(owner), self);
        self.check_natural_value(value, &env)
    }

    // A failed constant fold may just mean a parameter is still symbolic.
    // Reject unrepresentable operations only on the selected path.
    fn check_static_path(
        &self,
        expr: &HirBodyExpr,
        env: &TirConstEnv,
        natural: bool,
        expected: &'static str,
    ) -> Result<(), CompileError> {
        use HirExprNode as E;
        let visit = |expr: &HirBodyExpr| self.check_static_path(expr, env, natural, expected);
        let invalid = |actual: String| {
            CompileError::lowering_at(
                TirError::TypeMismatch {
                    expected: expected.into(),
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
                    self.check_static_path(&arg.value, env, math, expected)?;
                }
                if natural && !math {
                    env.check_natural_call(expr, self)?;
                }
            }
            E::Select { arms, .. } => {
                let mut fallback = None;
                for arm in arms {
                    if matches!(&arm.pattern.node, E::Ident(name) if name == "default") {
                        fallback = Some(&arm.value);
                        continue;
                    }
                    self.check_static_path(&arm.pattern, env, false, expected)?;
                    let selected = env.const_bool_value(&arm.pattern, self).or_else(|| {
                        env.condition_number(&arm.pattern, self)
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
                self.check_static_path(target, env, false, expected)?;
                if let Some(value) = env.selected_match_value(target, arms, self) {
                    visit(value)?;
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
        self.fold_integer(self.current_owner()?, expr)
    }

    // None represents a symbolic operand. Overflow and invalid arithmetic
    // on known operands are errors, never deferred integer conversions.
    fn fold_integer(&self, owner: DefId, expr: &HirBodyExpr) -> Result<Option<i128>, CompileError> {
        let invalid =
            || CompileError::lowering_at(TirError::InvalidElaborationExpression, expr.span());
        let eval = |e: &HirBodyExpr| self.fold_integer(owner, e);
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
                    return Ok(self.nat_value(id, &item.value).map(i128::from));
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
                return crate::ir::const_mir::checked_integer_binary(
                    (*op).into(),
                    a,
                    b,
                    expr.span(),
                );
            }
            _ => {
                let value = self.nat_value(owner, expr);
                if value.is_none() && matches!(expr.node, HirExprNode::Call { .. }) {
                    let env =
                        TirConstEnv::from_generics(owner, self.signature_generics(owner), self);
                    env.check_natural_call(expr, self)?;
                }
                return Ok(value.map(i128::from));
            }
        };
        Ok(Some(n))
    }
}
