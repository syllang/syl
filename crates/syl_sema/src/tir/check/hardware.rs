use crate::tir::{
    BindingRef, TirConstTerm, TirType, TypePhaseChecker, consts::TirConstEnv,
    return_type::ReturnTypeResolver,
};
use crate::{CompileError, TirError, binding::ActualFormalBinder, hir::view::HirDesignViewExt};
use syl_hir::{HirBodyExpr, HirCallArg, HirExprNode, LocalId, resolution::HirResolution};
use syl_span::Span;
use syl_syntax::{BinaryOp, UnaryOp};

fn literal(expr: &HirBodyExpr) -> Option<i128> {
    match &expr.node {
        HirExprNode::Int(n) => Some(i128::from(*n)),
        HirExprNode::Group(inner) => literal(inner),
        HirExprNode::Unary {
            op: UnaryOp::Neg,
            expr,
        } => literal(expr)?.checked_neg(),
        HirExprNode::Binary { op, left, right } => {
            let a = literal(left)?;
            let b = literal(right)?;
            match op {
                BinaryOp::Add => a.checked_add(b),
                BinaryOp::Sub => a.checked_sub(b),
                BinaryOp::Mul => a.checked_mul(b),
                BinaryOp::Div => a.checked_div(b),
                BinaryOp::Rem => a.checked_rem(b),
                _ => None,
            }
        }
        _ => None,
    }
}

impl TypePhaseChecker {
    pub(super) fn hardware_width(&self, ty: &TirType) -> Option<u64> {
        match ty {
            TirType::Bit => Some(1),
            TirType::UInt { width } | TirType::Bits { width } | TirType::SInt { width } => {
                match self.evaluated_const_term(width) {
                    TirConstTerm::NatLiteral(w) => Some(w),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    pub(super) fn check_range(
        &self,
        ty: &TirType,
        n: i128,
        span: Span,
    ) -> Result<(), CompileError> {
        // Literal arithmetic is checked in i128 before comparison.
        let signed = matches!(ty, TirType::SInt { .. });
        let fits = if !signed && n < 0 {
            false
        } else if let Some(width) = self.hardware_width(ty) {
            if width == 0 {
                false
            } else if width >= 128 || (!signed && width == 127) {
                true
            } else if signed {
                let limit = 1_i128 << (width - 1);
                (-limit..limit).contains(&n)
            } else {
                n < (1_i128 << width)
            }
        } else {
            true
        };
        if !fits {
            return Err(CompileError::lowering_at(
                TirError::LiteralOutOfRange {
                    value: n,
                    ty: ty.label(),
                },
                span,
            ));
        }
        Ok(())
    }

    pub(in crate::tir) fn check_hardware_type(
        &self,
        expected: &TirType,
        expr: &HirBodyExpr,
    ) -> Result<(), CompileError> {
        let owner = self.current_owner()?;
        match &expr.node {
            HirExprNode::Group(inner) => return self.check_hardware_type(expected, inner),
            HirExprNode::Match { arms, .. } => {
                return arms
                    .iter()
                    .try_for_each(|arm| self.check_hardware_type(expected, &arm.value));
            }
            HirExprNode::Select { arms, .. } => {
                return arms
                    .iter()
                    .try_for_each(|arm| self.check_hardware_type(expected, &arm.value));
            }
            _ => {}
        }
        let actual = self.infer_expr_type(owner, expr);
        if matches!(
            expected,
            TirType::Bit | TirType::UInt { .. } | TirType::SInt { .. } | TirType::Bits { .. }
        ) && matches!(actual, TirType::Nat)
            && let Some(n) = literal(expr).or_else(|| {
                if let Some(HirResolution::Local(id)) =
                    self.hir.expr_resolution(owner, expr).ok().flatten()
                {
                    return self.local_nats.get(&id).copied().map(i128::from);
                }
                TirConstEnv::from_generics(owner, &[], self)
                    .const_nat_value(expr, self)
                    .map(i128::from)
            })
        {
            return self.check_range(expected, n, expr.span());
        }
        if !self.expr_compatible_for_return(expected, expr) {
            if matches!(expected, TirType::Reset { .. }) && !matches!(actual, TirType::Reset { .. })
            {
                return Err(CompileError::lowering_at(
                    TirError::UnsafeResetDrive {
                        expected: expected.label(),
                        actual: actual.label(),
                    },
                    expr.span(),
                ));
            }
            return Err(CompileError::lowering_at(
                TirError::TypeMismatch {
                    expected: expected.label(),
                    actual: actual.label(),
                },
                expr.span(),
            ));
        }
        Ok(())
    }

    pub(super) fn check_local_value(
        &self,
        id: Option<LocalId>,
        value: &HirBodyExpr,
        errors: &mut Vec<CompileError>,
    ) {
        if let Some(ty) = id
            .and_then(|id| self.binding_types.get(&BindingRef::Local(id)))
            .and_then(|id| self.type_table.get(*id))
        {
            Self::record_recoverable(errors, self.check_hardware_type(ty, value));
        }
    }

    pub(super) fn check_operands(
        &self,
        op: BinaryOp,
        left: &HirBodyExpr,
        right: &HirBodyExpr,
    ) -> Result<(), CompileError> {
        if matches!(op, BinaryOp::Shl) {
            return Ok(());
        }
        let owner = self.current_owner()?;
        let lhs = self.infer_expr_type(owner, left);
        let rhs = self.infer_expr_type(owner, right);
        if matches!(lhs, TirType::Nat | TirType::Unknown) {
            self.check_hardware_type(&rhs, left)
        } else {
            self.check_hardware_type(&lhs, right)
        }
    }

    pub(super) fn check_call_types(
        &self,
        callee: &HirBodyExpr,
        args: &[HirCallArg],
    ) -> Result<(), CompileError> {
        let owner = self.current_owner()?;
        let extension = self.extension_method_call(owner, callee);
        let (def, receiver) = if let Some(method) = extension {
            (method.method, Some(method.receiver))
        } else if let Some(root) = self.callee_root(callee)
            && let Some(HirResolution::Def(def)) = self.hir.expr_resolution(owner, root)?
        {
            (def, None)
        } else {
            return Ok(());
        };
        let params = if let Some(map) = self.hir.maps().get(&def) {
            map.params.as_slice()
        } else if let Some(cell) = self.hir.callables().get(&def) {
            cell.params()
        } else {
            return Ok(());
        };
        let name = self.hir.def_name(def).unwrap_or("<call>");
        let bindings = ReturnTypeResolver::new(self, owner, def, callee).generic_bindings()?;
        let mut binder = ActualFormalBinder::new(params);
        for (label, value) in receiver
            .into_iter()
            .map(|r| (None, r))
            .chain(args.iter().map(|arg| (arg.name.as_deref(), &arg.value)))
        {
            let formal = binder.resolve(name, label, value.span())?;
            let ty = self
                .type_from_mir_type_ref(def, &formal.ty)?
                .substitute(&bindings);
            let actual = self.infer_expr_type(owner, value);
            // A producer can feed a consumer, or a parent may forward its own view.
            // Both endpoints must instantiate the same interface and payload.
            if let (TirType::View { base: a, .. }, TirType::View { base: b, .. }) = (&ty, &actual)
                && self.types_compatible_for_return(a, b, false)
            {
                continue;
            }
            self.check_hardware_type(&ty, value)?;
        }
        Ok(())
    }
}
