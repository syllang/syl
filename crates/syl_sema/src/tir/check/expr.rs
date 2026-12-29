use super::super::{BuiltinIntrinsic, BuiltinResolver, HardwareBlockMode, Phase, TypePhaseChecker};
use crate::{
    CompileError, EirError, TirError,
    hir::resolve::HirResolution,
    hir::view::HirDesignViewExt,
    hir::{HirBodyExpr, HirCallArg, HirDefKind, HirExprNode, HirNamedExpr, HirSelectArm},
    ir::mir::MirTypeRef,
};
use syl_hir::DefId;
use syl_span::Span;
use syl_syntax::{BinaryOp, UnaryOp};

impl TypePhaseChecker {
    pub(in crate::tir) fn check_map_expr(
        &mut self,
        expr: &HirBodyExpr,
        errors: &mut Vec<CompileError>,
    ) -> Result<(), CompileError> {
        self.checked_exprs += 1;
        Self::record_recoverable(errors, self.record_phase(expr, Phase::Comb));
        match &expr.node {
            HirExprNode::Place { .. }
            | HirExprNode::Block(_)
            | HirExprNode::CompileError { .. }
            | HirExprNode::Range { .. }
            | HirExprNode::Unsupported => Err(CompileError::lowering_at(
                TirError::InvalidElaborationExpression,
                expr.span(),
            )),
            HirExprNode::Unary { op, expr } => {
                Self::record_recoverable(errors, self.check_hardware_unary_op(*op, expr.span()));
                self.check_map_expr(expr, errors)
            }
            HirExprNode::Group(expr) | HirExprNode::GenericApp { callee: expr, .. } => {
                self.check_map_expr(expr, errors)
            }
            HirExprNode::Field { base, .. } => {
                self.check_map_expr(base, errors)?;
                self.check_field_projection(expr, errors)
            }
            HirExprNode::Index { base, index } => {
                self.check_array_index(base, index, errors)?;
                self.check_map_expr(base, errors)?;
                if let HirExprNode::Range { start, end } = &index.node {
                    self.check_map_expr(start, errors)?;
                    self.check_map_expr(end, errors)?;
                    self.check_slice_bounds(base, (start, end), index.span(), errors)
                } else {
                    self.check_map_expr(index, errors)
                }
            }
            HirExprNode::Binary {
                op, left, right, ..
            } => {
                Self::record_recoverable(errors, self.check_hardware_binary_op(*op, expr.span()));
                Self::record_recoverable(errors, self.check_operands(*op, left, right));
                self.check_map_expr(left, errors)?;
                self.check_map_expr(right, errors)
            }
            HirExprNode::Call { callee, args } => {
                Self::record_recoverable(errors, self.check_call_types(callee, args));
                self.check_map_call(callee, args, errors)
            }
            HirExprNode::Aggregate { ty, fields } => {
                Self::record_recoverable(
                    errors,
                    self.check_aggregate_fields(ty, fields, expr.span()),
                );
                for field in fields {
                    self.check_map_expr(&field.value, errors)?;
                }
                Ok(())
            }
            HirExprNode::Match { expr: target, arms } => {
                self.check_patterns(
                    target,
                    &self.infer_expr_type(self.current_owner()?, target),
                    arms,
                    errors,
                );
                self.check_map_expr(target, errors)?;
                for arm in arms {
                    self.check_map_expr(&arm.value, errors)?;
                }
                self.check_branch_types(arms.iter().map(|arm| &arm.value), errors);
                Ok(())
            }
            HirExprNode::Select { arms, .. } => {
                Self::record_recoverable(errors, self.check_select_has_default(arms, expr.span()));
                for arm in arms {
                    self.check_map_expr(&arm.pattern, errors)?;
                    self.check_map_expr(&arm.value, errors)?;
                }
                self.check_branch_types(arms.iter().map(|arm| &arm.value), errors);
                Ok(())
            }
            HirExprNode::Ident(_) | HirExprNode::Int(_) | HirExprNode::Str(_) => Ok(()),
            HirExprNode::Bool(_) => Err(CompileError::lowering_at(
                TirError::BoolInHardwareValue,
                expr.span(),
            )),
            _ => Err(CompileError::lowering_at(
                TirError::InvalidElaborationExpression,
                expr.span(),
            )),
        }
    }

    fn check_field_projection(
        &self,
        expr: &HirBodyExpr,
        errors: &mut Vec<CompileError>,
    ) -> Result<(), CompileError> {
        use crate::tir::TirType;
        let HirExprNode::Field { base, field } = &expr.node else {
            return Ok(());
        };
        let ty = self.infer_expr_type(self.current_owner()?, base);
        // View membership and direction are checked by the capability pass.
        // A packed value has no implied flattened name for a missing field.
        if matches!(
            ty.endpoint_element(),
            TirType::Unknown | TirType::View { .. }
        ) || self.hir.enum_variant_expr(expr).is_some()
        {
            return Ok(());
        }
        if self.field_type_for(&ty, field).is_none() {
            errors.push(CompileError::lowering_at(
                TirError::UnknownAggregateField {
                    ty: ty.label(),
                    field: field.clone(),
                },
                expr.span(),
            ));
        } else if matches!(ty, TirType::Array { .. })
            && ty.definition().and_then(|id| self.hir.def_kind(id)) == Some(HirDefKind::Bundle)
        {
            // Bundle arrays interleave the fields of successive elements.
            // A single part-select would silently access only the first one.
            let name = self.expr_name(base).unwrap_or_else(|| "items".into());
            errors.push(CompileError::lowering_at(
                TirError::TypeMismatch {
                    expected: format!("an indexed bundle, for example {name}[i].{field}"),
                    actual: ty.label(),
                },
                expr.span(),
            ));
        }
        Ok(())
    }

    fn check_array_index(
        &self,
        base: &HirBodyExpr,
        index: &HirBodyExpr,
        errors: &mut Vec<CompileError>,
    ) -> Result<(), CompileError> {
        use super::super::TirType as T;
        let owner = self.current_owner()?;
        if matches!(self.infer_expr_type(owner, base), T::Array { .. })
            && !self.root_has_kind(base, |k| matches!(k, syl_hir::HirLocalKind::Mem))
        {
            let ty = self.infer_expr_type(owner, index);
            if !matches!(ty, T::UInt { .. } | T::Bit | T::Nat | T::Unknown) {
                errors.push(CompileError::lowering_at(
                    TirError::TypeMismatch {
                        expected: "unsigned array index (UInt, Bit or nat)".into(),
                        actual: ty.label(),
                    },
                    index.span(),
                ));
            }
        }
        Ok(())
    }

    fn check_slice_bounds(
        &self,
        base: &HirBodyExpr,
        (start, end): (&HirBodyExpr, &HirBodyExpr),
        span: Span,
        errors: &mut Vec<CompileError>,
    ) -> Result<(), CompileError> {
        let owner = self.current_owner()?;
        let width = self.packed_width(&self.infer_expr_type(owner, base));
        if !matches!((self.nat_value(owner,start),self.nat_value(owner,end)), (Some(h),Some(l)) if h >= l && h < u64::from(u32::MAX) && width.is_none_or(|n|h<n))
        {
            errors.push(CompileError::lowering_at(
                EirError::InvalidFormat {
                    message:
                        "slice bounds must be descending nonnegative constants within the operand"
                            .into(),
                },
                span,
            ));
        }
        Ok(())
    }

    pub(in crate::tir) fn check_hardware_value_expr(
        &mut self,
        expr: &HirBodyExpr,
        errors: &mut Vec<CompileError>,
    ) -> Result<(), CompileError> {
        Self::record_recoverable(errors, self.record_phase(expr, Phase::Hardware));
        match &expr.node {
            HirExprNode::Ident(_) => self.check_memory_value(expr, errors),
            HirExprNode::Int(_) | HirExprNode::Str(_) => Ok(()),
            HirExprNode::Bool(_) => {
                errors.push(CompileError::lowering_at(
                    TirError::BoolInHardwareValue,
                    expr.span(),
                ));
                Ok(())
            }
            HirExprNode::Unary { op, expr } => {
                Self::record_recoverable(errors, self.check_hardware_unary_op(*op, expr.span()));
                self.check_hardware_value_expr(expr, errors)
            }
            HirExprNode::Group(expr) => self.check_hardware_value_expr(expr, errors),
            HirExprNode::GenericApp { callee, .. } => {
                self.check_hardware_value_expr(callee, errors)
            }
            HirExprNode::Field { base, .. } => {
                self.check_hardware_value_expr(base, errors)?;
                self.check_field_projection(expr, errors)
            }
            HirExprNode::Index { base, index } => {
                self.check_array_index(base, index, errors)?;
                if let HirExprNode::Range { start, end } = &index.node {
                    self.check_hardware_value_expr(base, errors)?;
                    self.check_slice_bounds(base, (start, end), index.span(), errors)
                } else {
                    self.check_memory_operand(base, errors)?;
                    self.check_hardware_value_expr(index, errors)
                }
            }
            HirExprNode::Binary {
                op, left, right, ..
            } => {
                Self::record_recoverable(errors, self.check_hardware_binary_op(*op, expr.span()));
                Self::record_recoverable(errors, self.check_operands(*op, left, right));
                self.check_hardware_value_expr(left, errors)?;
                self.check_hardware_value_expr(right, errors)
            }
            HirExprNode::Call { callee, args } => {
                Self::record_recoverable(errors, self.check_call_types(callee, args));
                self.check_hardware_value_call(callee, args, errors)
            }
            HirExprNode::Place { .. }
            | HirExprNode::Block(_)
            | HirExprNode::CompileError { .. }
            | HirExprNode::Range { .. }
            | HirExprNode::Unsupported => {
                errors.push(CompileError::lowering_at(
                    EirError::UnsupportedHardwareValueExpression,
                    expr.span(),
                ));
                Ok(())
            }
            HirExprNode::Aggregate { ty, fields } => {
                Self::record_recoverable(
                    errors,
                    self.check_aggregate_fields(ty, fields, expr.span()),
                );
                for field in fields {
                    self.check_hardware_value_expr(&field.value, errors)?;
                }
                Ok(())
            }
            HirExprNode::Match { expr: target, arms } => {
                self.check_patterns(
                    target,
                    &self.infer_expr_type(self.current_owner()?, target),
                    arms,
                    errors,
                );
                self.check_hardware_value_expr(target, errors)?;
                for arm in arms {
                    self.check_hardware_value_expr(&arm.value, errors)?;
                }
                self.check_branch_types(arms.iter().map(|arm| &arm.value), errors);
                Ok(())
            }
            HirExprNode::Select { arms, .. } => {
                Self::record_recoverable(errors, self.check_select_has_default(arms, expr.span()));
                for arm in arms {
                    if !self.is_default_select_pattern(&arm.pattern) {
                        self.check_hardware_value_expr(&arm.pattern, errors)?;
                    }
                    self.check_hardware_value_expr(&arm.value, errors)?;
                }
                self.check_branch_types(arms.iter().map(|arm| &arm.value), errors);
                Ok(())
            }
            _ => {
                errors.push(CompileError::lowering_at(
                    EirError::UnsupportedHardwareValueExpression,
                    expr.span(),
                ));
                Ok(())
            }
        }
    }

    pub(in crate::tir) fn check_hardware_value_call(
        &mut self,
        callee: &HirBodyExpr,
        args: &[HirCallArg],
        errors: &mut Vec<CompileError>,
    ) -> Result<(), CompileError> {
        if let Some(result) = self.bit_call(self.current_owner()?, callee, args) {
            Self::record_recoverable(errors, result);
            if self.expr_name(callee).as_deref() == Some("mem_read_comb")
                && let Some((mem, rest)) = args.split_first()
            {
                self.check_memory_operand(&mem.value, errors)?;
                return self.check_generator_args(rest, errors);
            }
            return self.check_generator_args(args, errors);
        }
        if let Some(name) = self.hardware_generator_name(callee) {
            errors.push(CompileError::lowering_at(
                EirError::HardwareGeneratorCallInExpression { name },
                callee.span(),
            ));
        } else {
            self.check_generator_args(args, errors)?;
            if let Some(call) = Self::record_recoverable(
                errors,
                self.checked_extension_method_call(self.current_owner()?, callee),
            )
            .flatten()
                && self.hir.def_kind(call.method) == Some(HirDefKind::Map)
            {
                return self.check_hardware_value_expr(call.receiver, errors);
            }
            let Some(name) = self.expr_name(callee) else {
                errors.push(CompileError::lowering_at(
                    EirError::UnsupportedHardwareValueExpression,
                    callee.span(),
                ));
                return Ok(());
            };
            let builtin =
                BuiltinResolver::new(&self.hir, self.current_owner).resolve_call_callee(callee);
            if matches!(
                builtin,
                Some(BuiltinIntrinsic::HighZ | BuiltinIntrinsic::Zero)
            ) || self.is_map_callee(callee)
            {
                return Ok(());
            }
            if let Some(kind) = builtin
                && matches!(
                    kind,
                    BuiltinIntrinsic::Assert
                        | BuiltinIntrinsic::Log
                        | BuiltinIntrinsic::Error
                        | BuiltinIntrinsic::MemWrite
                        | BuiltinIntrinsic::MemReadSync
                )
            {
                let error = match kind {
                    BuiltinIntrinsic::Log => EirError::LogStatementOnly,
                    BuiltinIntrinsic::Assert => EirError::AssertionStatementOnly,
                    BuiltinIntrinsic::Error => EirError::RuntimeErrorStatementOnly,
                    BuiltinIntrinsic::MemWrite | BuiltinIntrinsic::MemReadSync => {
                        EirError::MemoryOpStatementOnly
                    }
                    BuiltinIntrinsic::HighZ | BuiltinIntrinsic::Zero => unreachable!(),
                };
                errors.push(CompileError::lowering_at(error, callee.span()));
                for arg in args {
                    self.check_hardware_value_expr(&arg.value, errors)?;
                }
                return Ok(());
            }
            errors.push(CompileError::lowering_at(
                EirError::UnknownHardwareValueCall { name },
                callee.span(),
            ));
        }
        for arg in args {
            self.check_hardware_value_expr(&arg.value, errors)?;
        }
        Ok(())
    }

    pub(in crate::tir) fn check_hardware_place_expr(
        &mut self,
        callee: &HirBodyExpr,
        args: &[HirCallArg],
        mode: HardwareBlockMode,
        errors: &mut Vec<CompileError>,
    ) -> Result<(), CompileError> {
        self.check_generator_args(args, errors)?;
        Self::record_recoverable(errors, self.check_call_types_in(callee, args, mode));
        if self.hardware_generator_name(callee).is_some() {
            Self::record_recoverable(errors, self.record_phase(callee, Phase::Hardware));
            return Ok(());
        }
        self.check_hardware_value_call(callee, args, errors)
    }

    fn check_map_call(
        &mut self,
        callee: &HirBodyExpr,
        args: &[HirCallArg],
        errors: &mut Vec<CompileError>,
    ) -> Result<(), CompileError> {
        if let Some(result) = self.bit_call(self.current_owner()?, callee, args) {
            Self::record_recoverable(errors, result);
            return self.check_generator_args(args, errors);
        }
        if let Some(name) = self.hardware_generator_name(callee) {
            errors.push(CompileError::lowering_at(
                EirError::HardwareGeneratorCallInMap { name },
                callee.span(),
            ));
        } else {
            if let Some(call) = Self::record_recoverable(
                errors,
                self.checked_extension_method_call(self.current_owner()?, callee),
            )
            .flatten()
                && self.hir.def_kind(call.method) == Some(HirDefKind::Map)
            {
                self.check_map_expr(call.receiver, errors)?;
                for arg in args {
                    self.check_map_expr(&arg.value, errors)?;
                }
                return Ok(());
            }
            let Some(name) = self.expr_name(callee) else {
                errors.push(CompileError::lowering_at(
                    TirError::InvalidElaborationExpression,
                    callee.span(),
                ));
                for arg in args {
                    self.check_map_expr(&arg.value, errors)?;
                }
                return Ok(());
            };
            let builtin =
                BuiltinResolver::new(&self.hir, self.current_owner).resolve_call_callee(callee);
            if !matches!(
                builtin,
                Some(BuiltinIntrinsic::HighZ | BuiltinIntrinsic::Zero)
            ) && !self.is_map_callee(callee)
            {
                if let Some(kind) = builtin
                    && matches!(
                        kind,
                        BuiltinIntrinsic::Assert
                            | BuiltinIntrinsic::Log
                            | BuiltinIntrinsic::Error
                            | BuiltinIntrinsic::MemWrite
                            | BuiltinIntrinsic::MemReadSync
                    )
                {
                    let error = match kind {
                        BuiltinIntrinsic::Log => EirError::LogStatementOnly,
                        BuiltinIntrinsic::Assert => EirError::AssertionStatementOnly,
                        BuiltinIntrinsic::Error => EirError::RuntimeErrorStatementOnly,
                        BuiltinIntrinsic::MemWrite | BuiltinIntrinsic::MemReadSync => {
                            EirError::MemoryOpStatementOnly
                        }
                        BuiltinIntrinsic::HighZ | BuiltinIntrinsic::Zero => unreachable!(),
                    };
                    errors.push(CompileError::lowering_at(error, callee.span()));
                } else {
                    errors.push(CompileError::lowering_at(
                        EirError::UnknownHardwareValueCall { name },
                        callee.span(),
                    ));
                }
            }
        }
        for arg in args {
            self.check_map_expr(&arg.value, errors)?;
        }
        Ok(())
    }

    pub(in crate::tir) fn check_generator_args(
        &mut self,
        args: &[HirCallArg],
        errors: &mut Vec<CompileError>,
    ) -> Result<(), CompileError> {
        for arg in args {
            self.check_hardware_value_expr(&arg.value, errors)?;
        }
        Ok(())
    }

    pub(in crate::tir) fn check_place_expr(
        &mut self,
        expr: &HirBodyExpr,
        errors: &mut Vec<CompileError>,
    ) -> Result<(), CompileError> {
        Self::record_recoverable(errors, self.record_phase(expr, Phase::Hardware));
        match &expr.node {
            HirExprNode::Ident(_) => Ok(()),
            HirExprNode::Field { base, .. } => {
                self.check_place_expr(base, errors)?;
                self.check_field_projection(expr, errors)
            }
            HirExprNode::Index { base, index } => {
                self.check_array_index(base, index, errors)?;
                self.check_place_expr(base, errors)?;
                if let HirExprNode::Range { start, end } = &index.node {
                    self.check_slice_bounds(base, (start, end), index.span(), errors)
                } else {
                    self.check_hardware_value_expr(index, errors)
                }
            }
            HirExprNode::Group(expr) => self.check_place_expr(expr, errors),
            _ => {
                errors.push(CompileError::lowering_at(
                    EirError::UnsupportedHardwareValueExpression,
                    expr.span(),
                ));
                Ok(())
            }
        }
    }

    fn check_hardware_unary_op(&self, op: UnaryOp, span: Span) -> Result<(), CompileError> {
        if matches!(op, UnaryOp::Not) {
            return Err(CompileError::lowering_at(
                TirError::SoftwareOperatorInHardware {
                    op: <&'static str>::from(op).to_string(),
                },
                span,
            ));
        }
        Ok(())
    }

    fn check_hardware_binary_op(&self, op: BinaryOp, span: Span) -> Result<(), CompileError> {
        if matches!(op, BinaryOp::OrOr | BinaryOp::AndAnd) {
            return Err(CompileError::lowering_at(
                TirError::SoftwareOperatorInHardware {
                    op: <&'static str>::from(op).to_string(),
                },
                span,
            ));
        }
        Ok(())
    }

    fn check_select_has_default(
        &self,
        arms: &[HirSelectArm],
        span: Span,
    ) -> Result<(), CompileError> {
        for arm in arms {
            if !self.is_default_select_pattern(&arm.pattern)
                && !matches!(
                    self.infer_expr_type(self.current_owner()?, &arm.pattern),
                    crate::tir::TirType::Bit
                )
            {
                return Err(CompileError::lowering_at(
                    crate::CapabilityError::SelectGuardRequiresBit,
                    arm.pattern.span(),
                ));
            }
        }
        if arms
            .iter()
            .any(|arm| self.is_default_select_pattern(&arm.pattern))
        {
            return Ok(());
        }
        Err(CompileError::lowering_at(
            TirError::SelectRequiresDefault,
            span,
        ))
    }

    fn check_aggregate_fields(
        &self,
        ty: &MirTypeRef,
        fields: &[HirNamedExpr],
        span: Span,
    ) -> Result<(), CompileError> {
        let owner = self.current_owner()?;
        let aggregate_ty = self.type_from_mir_type_ref(owner, ty)?;
        let Some(bundle_def) = aggregate_ty.definition() else {
            return Err(CompileError::lowering_at(
                EirError::UnsupportedHardwareValueExpression,
                span,
            ));
        };
        let Some(bundle) = self.hir.bundles().get(&bundle_def) else {
            return Err(CompileError::lowering_at(
                EirError::UnsupportedHardwareValueExpression,
                span,
            ));
        };
        for field in fields {
            if let Some(ty) = self.field_type_for(&aggregate_ty, &field.name) {
                self.check_hardware_type(&ty, &field.value)?;
            }
            if !bundle.fields.iter().any(|decl| decl.name == field.name) {
                return Err(CompileError::lowering_at(
                    TirError::UnknownAggregateField {
                        ty: aggregate_ty.label(),
                        field: field.name.clone(),
                    },
                    field.value.span(),
                ));
            }
        }
        for field in &bundle.fields {
            if !fields.iter().any(|provided| provided.name == field.name) {
                return Err(CompileError::lowering_at(
                    TirError::MissingAggregateField {
                        ty: aggregate_ty.label(),
                        field: field.name.clone(),
                    },
                    span,
                ));
            }
        }
        Ok(())
    }

    fn is_default_select_pattern(&self, expr: &HirBodyExpr) -> bool {
        matches!(&expr.node, HirExprNode::Ident(name) if name == "default")
    }

    pub(in crate::tir) fn hardware_generator_name(&self, callee: &HirBodyExpr) -> Option<String> {
        let root = self.callee_root(callee)?;
        let owner = self.current_owner().ok()?;
        match self.hir.expr_resolution(owner, root).ok()? {
            Some(HirResolution::Def(def)) if self.is_generator_def(def) => {
                self.hir.def_name(def).map(str::to_string)
            }
            _ => None,
        }
    }

    fn is_map_callee(&self, callee: &HirBodyExpr) -> bool {
        let Ok(owner) = self.current_owner() else {
            return false;
        };
        self.map_callee_def(owner, callee).is_some()
    }

    pub(in crate::tir) fn map_callee_def(
        &self,
        owner: DefId,
        callee: &HirBodyExpr,
    ) -> Option<DefId> {
        let root = self.callee_root(callee)?;
        match self.hir.expr_resolution(owner, root).ok()? {
            Some(HirResolution::Def(def)) if self.hir.def_kind(def) == Some(HirDefKind::Map) => {
                Some(def)
            }
            _ => None,
        }
    }

    fn is_generator_def(&self, def: DefId) -> bool {
        matches!(
            self.hir.def_kind(def),
            Some(HirDefKind::Cell | HirDefKind::ExternCell)
        )
    }

    pub(in crate::tir) fn callee_root<'b>(
        &self,
        callee: &'b HirBodyExpr,
    ) -> Option<&'b HirBodyExpr> {
        let mut current = callee;
        loop {
            match &current.node {
                HirExprNode::Ident(_) => return Some(current),
                HirExprNode::GenericApp { callee, .. } | HirExprNode::Group(callee) => {
                    current = callee;
                }
                _ => return None,
            }
        }
    }

    pub(in crate::tir) fn expr_name(&self, expr: &HirBodyExpr) -> Option<String> {
        let mut current = expr;
        loop {
            match &current.node {
                HirExprNode::Ident(name) => return Some(name.clone()),
                HirExprNode::GenericApp { callee, .. } | HirExprNode::Group(callee) => {
                    current = callee;
                }
                _ => return None,
            }
        }
    }
}
