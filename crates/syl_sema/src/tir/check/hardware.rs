use crate::tir::{
    BindingRef, HardwareBlockMode, TirConstTerm, TirType, TypePhaseChecker,
    return_type::ReturnTypeResolver,
};
use crate::{CompileError, TirError, binding::ActualFormalBinder, hir::view::HirDesignViewExt};
use syl_hir::{HirBodyExpr, HirCallArg, HirExprNode, LocalId, resolution::HirResolution};
use syl_span::Span;
use syl_syntax::BinaryOp;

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
        // The positive half of a 128-bit unsigned vector exceeds i128.
        if let HirExprNode::Int(n) = expr.node
            && n > u128::from(u64::MAX)
            && matches!(
                expected,
                TirType::Bit | TirType::UInt { .. } | TirType::Bits { .. } | TirType::SInt { .. }
            )
        {
            let required = u64::from(128 - n.leading_zeros())
                + u64::from(matches!(expected, TirType::SInt { .. }));
            if let Some(w) = self.hardware_width(expected)
                && w < required
            {
                return Err(CompileError::lowering_at(
                    TirError::TypeMismatch {
                        expected: format!("literal fitting {w} bits"),
                        actual: format!(
                            "integer literal {n} out of range for {}",
                            expected.label()
                        ),
                    },
                    expr.span(),
                ));
            }
            return Ok(());
        }
        let actual = self.infer_expr_type(owner, expr);
        if matches!(
            expected,
            TirType::Bit | TirType::UInt { .. } | TirType::SInt { .. } | TirType::Bits { .. }
        ) && matches!(actual, TirType::Nat)
            && let Some(n) = self.hardware_integer(expr)?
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
        if matches!(op, BinaryOp::Shl | BinaryOp::Shr | BinaryOp::AShr) {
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
        self.check_call_types_in(callee, args, HardwareBlockMode::Normal)
    }

    pub(super) fn check_call_types_in(
        &self,
        callee: &HirBodyExpr,
        args: &[HirCallArg],
        mode: HardwareBlockMode,
    ) -> Result<(), CompileError> {
        let owner = self.current_owner()?;
        if matches!(
            crate::tir::BuiltinResolver::new(&self.hir, Some(owner)).resolve_call_callee(callee),
            Some(crate::tir::BuiltinIntrinsic::Zero | crate::tir::BuiltinIntrinsic::HighZ)
        ) {
            if let HirExprNode::GenericApp { args, .. } = &callee.node {
                let [arg] = args.as_slice() else {
                    return Err(CompileError::lowering_at(
                        TirError::TypeMismatch {
                            expected: "one type argument".into(),
                            actual: args.len().to_string(),
                        },
                        callee.span(),
                    ));
                };
                self.check_kind(owner, arg, "type")?;
                self.type_from_mir_type_ref(owner, arg)?;
            }
            return Ok(());
        }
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
            let ty = self.instantiated_type(def, &formal.ty, &bindings)?;
            let actual = self.infer_expr_type(owner, value);
            // Directions are checked against the actual endpoint's capabilities.
            // Type identity, payload, and array shape must still be known here.
            if matches!(ty.endpoint_element(), TirType::View { .. }) {
                if !self.compatible_view_arguments(&ty, &actual) {
                    return Err(CompileError::lowering_at(
                        TirError::TypeMismatch {
                            expected: ty.label(),
                            actual: actual.label(),
                        },
                        value.span(),
                    ));
                }
                continue;
            }
            self.check_hardware_type(&ty, value)?;
        }
        // A generic branch must have a well-typed signature. Its body is
        // instantiated only if the caller's static control flow selects it.
        match mode {
            HardwareBlockMode::Normal => self.check_specialization(def, &bindings),
            HardwareBlockMode::Control => Ok(()),
        }
    }

    // Recheck the body under concrete arguments, leaving the shared TIR
    // parametric. Recursive calls are diagnosed by the normal cycle check.
    fn check_specialization(
        &self,
        def: syl_hir::DefId,
        bindings: &std::collections::BTreeMap<LocalId, crate::tir::TirGenericArg>,
    ) -> Result<(), CompileError> {
        use crate::tir::TirGenericArg;
        if bindings.is_empty() || self.specialization_stack.contains(&def) {
            return Ok(());
        }
        let mut child = Self::new(self.hir.clone());
        child.current_owner = Some(def);
        child.specialization_stack = self.specialization_stack.clone();
        child.specialization_stack.insert(def);
        for (id, arg) in bindings {
            match arg {
                TirGenericArg::Const(term) => match self.evaluated_const_term(term) {
                    TirConstTerm::NatLiteral(n) => {
                        child.local_nats.insert(*id, n);
                    }
                    TirConstTerm::BoolLiteral(b) => {
                        child.local_bools.insert(*id, b);
                    }
                    _ => {}
                },
                TirGenericArg::Type(ty)
                    if self
                        .hir
                        .local(*id)
                        .is_some_and(|l| self.generic_kind(def, &l.name) == Some("type")) =>
                {
                    child.specialized_types.insert(*id, *ty.clone());
                }
                _ => {}
            }
        }
        if child.local_nats.is_empty()
            && child.local_bools.is_empty()
            && child.specialized_types.is_empty()
        {
            return Ok(());
        }
        let mut errors = Vec::new();
        if let Some(map) = self.hir.maps().get(&def) {
            child.check_map(def, map, &mut errors)?;
        } else if let Some(cell) = self.hir.callables().get(&def) {
            child.check_callable(def, cell, &mut errors)?;
        }
        // A selected static guard explains the invalid specialization more
        // precisely than any subsequent width or layout errors.
        errors
            .into_iter()
            .min_by_key(|e| {
                !matches!(
                    e.kind(),
                    crate::LoweringError::Tir(TirError::CompileTimeFailure { .. })
                )
            })
            .map_or(Ok(()), Err)
    }
}
