mod elab;
mod format;

use super::super::consts::{TirConstEnv, TirConstKind};
use super::super::{
    BindingKind, BuiltinIntrinsic, BuiltinResolver, HardwareBlockMode, Phase, TirType,
    TypePhaseChecker,
};
use crate::{
    CompileError, EirError,
    hir::resolve::HirResolution,
    hir::view::HirDesignViewExt,
    hir::{HirBlock, HirBodyExpr, HirExprNode, HirLocalKind, HirStmt},
};
use elab::{ElabAssignmentStmt, ElabForLoop, ElabVarStmt, HardwareCheckContext};
use syl_hir::LocalId;
use syl_span::Span;

struct PlaceCollectionCheck<'a> {
    id: Option<LocalId>,
    binding_name: &'a str,
    mode: HardwareBlockMode,
    range: &'a HirBodyExpr,
    body: &'a HirBlock,
    span: Span,
    env: &'a TirConstEnv,
}

impl TypePhaseChecker {
    pub(super) fn check_hardware_block(
        &mut self,
        body: &HirBlock,
        env: &TirConstEnv,
        mode: HardwareBlockMode,
        errors: &mut Vec<CompileError>,
    ) -> Result<TirConstEnv, CompileError> {
        let outer_names = env.visible.clone();
        let mut env = env.clone();
        self.checked_blocks += 1;
        for stmt in &body.stmts {
            // A block receives a copy of its parent's lexical bindings.
            match stmt {
                HirStmt::Mem { id, name, .. }
                | HirStmt::Reg { id, name, .. }
                | HirStmt::Signal { id, name, .. }
                | HirStmt::Let { id, name, .. }
                | HirStmt::Var { id, name, .. }
                | HirStmt::Const { id, name, .. } => {
                    if let Some(id) = id {
                        env.visible.insert(name.clone(), *id);
                    }
                }
                _ => {}
            }
            match stmt {
                HirStmt::While { span, .. } | HirStmt::Return(_, span) => errors.push(
                    CompileError::lowering_at(EirError::IllegalHardwareStatement, *span),
                ),
                HirStmt::Var {
                    id,
                    name,
                    ty,
                    value,
                    span,
                } => {
                    env = self.check_elab_var_stmt(
                        ElabVarStmt {
                            id: *id,
                            name,
                            ty: ty.as_ref(),
                            value: value.as_ref(),
                            span: *span,
                        },
                        &env,
                        errors,
                    )?;
                }
                HirStmt::ElabIf {
                    cond,
                    then_block,
                    else_block,
                    ..
                } => {
                    env = self.check_elab_if(
                        cond,
                        then_block,
                        else_block.as_ref(),
                        HardwareCheckContext {
                            env: &env,
                            mode,
                            errors,
                        },
                    )?;
                }
                HirStmt::ElabFor {
                    id,
                    name,
                    range,
                    body,
                    span,
                    ..
                } => {
                    env = self.check_elab_for(
                        ElabForLoop {
                            id: *id,
                            name,
                            span: *span,
                        },
                        range,
                        body,
                        HardwareCheckContext {
                            env: &env,
                            mode,
                            errors,
                        },
                    )?;
                }
                HirStmt::Const {
                    id,
                    name,
                    ty,
                    value,
                    span,
                    ..
                } => {
                    let local_id = Self::record_recoverable(
                        errors,
                        self.record_decl_local_binding(name, *id, *span, BindingKind::Const),
                    );
                    if let Some(ty) = ty
                        && let Some(explicit_ty) = Self::record_recoverable(
                            errors,
                            self.type_from_mir_type_ref(self.current_owner()?, ty),
                        )
                    {
                        Self::record_recoverable(
                            errors,
                            self.record_decl_local_type(name, *id, *span, explicit_ty.clone()),
                        );
                        Self::record_recoverable(errors, self.record_expr_type(value, explicit_ty));
                    }
                    if ty.is_none() {
                        let inferred = self.infer_expr_type(self.current_owner()?, value);
                        self.record_decl_local_type(name, *id, *span, inferred)?;
                    }
                    self.check_const_initializer(value, errors)?;
                    if ty.is_some() {
                        self.check_local_value(*id, value, errors);
                    }
                    Self::record_recoverable(errors, self.record_phase(value, Phase::Const));
                    // Preserve generic width identity instead of substituting a default.
                    if let Some(id) = local_id
                        && let syl_hir::HirExprNode::Call { callee, .. } = &value.node
                        && self.expr_name(callee).as_deref() == Some("bits_of")
                        && let syl_hir::HirExprNode::GenericApp { args, .. } = &callee.node
                        && let [arg] = args.as_slice()
                        && let Ok(ty) = self.type_from_mir_type_ref(self.current_owner()?, arg)
                        && let Some(term) = self.packed_term(&ty)
                    {
                        self.local_widths.insert(id, term);
                    }
                    if let Some(id) = local_id
                        && let Some(n) = env.const_nat_value(value, self)
                    {
                        self.local_nats.insert(id, n);
                    } else if let Some(id) = local_id
                        && let Some(b) = env.const_bool_value(value, self)
                    {
                        self.local_bools.insert(id, b);
                    } else if let Some(id) = local_id
                        && ty.as_ref().and_then(|t| t.path_name()) == Some("nat")
                        && let Some(term) = crate::tir::type_system::TirConstTermResolver::new(
                            self,
                            self.current_owner()?,
                        )
                        .nat_argument(value)
                    {
                        self.local_widths.insert(id, term);
                    }
                    if let Some(kind) = ty.as_ref().and_then(|ty| self.mir_type_kind(ty))
                        && let Some(local_id) = local_id
                    {
                        env = env.with_local_binding(
                            local_id,
                            kind,
                            env.value_for_kind(kind, value, self),
                        );
                    }
                }
                HirStmt::Let {
                    id,
                    name,
                    value,
                    span,
                    ty,
                    ..
                } => {
                    Self::record_recoverable(
                        errors,
                        self.record_decl_local_binding(name, *id, *span, BindingKind::Local),
                    );
                    if let Some(ty) = ty
                        && let Some(explicit_ty) = Self::record_recoverable(
                            errors,
                            self.type_from_mir_type_ref(self.current_owner()?, ty),
                        )
                    {
                        Self::record_recoverable(
                            errors,
                            self.record_decl_local_type(name, *id, *span, explicit_ty),
                        );
                    }
                    if let Some(value) = value {
                        if ty.is_none() {
                            let inferred = self.infer_expr_type(self.current_owner()?, value);
                            self.record_decl_local_type(name, *id, *span, inferred)?;
                        }
                        Self::record_recoverable(errors, self.record_phase(value, Phase::Hardware));
                        self.check_let_binding_expr(value, &env, mode, errors)?;
                        if ty.is_some() {
                            self.check_local_value(*id, value, errors);
                        }
                    }
                }
                HirStmt::Signal {
                    id,
                    name,
                    ty,
                    value,
                    span,
                    ..
                } => {
                    Self::record_recoverable(
                        errors,
                        self.record_decl_local_binding(name, *id, *span, BindingKind::Local),
                    );
                    if let Some(ty) = ty
                        && let Some(explicit_ty) = Self::record_recoverable(
                            errors,
                            self.type_from_mir_type_ref(self.current_owner()?, ty),
                        )
                    {
                        Self::record_recoverable(
                            errors,
                            self.record_decl_local_type(name, *id, *span, explicit_ty),
                        );
                    }
                    if let Some(value) = value {
                        Self::record_recoverable(errors, self.record_phase(value, Phase::Hardware));
                        self.check_signal_initializer_expr(value, mode, errors)?;
                        if ty.is_none() {
                            self.record_decl_local_type(
                                name,
                                *id,
                                *span,
                                self.infer_expr_type(self.current_owner()?, value),
                            )?;
                        } else {
                            self.check_local_value(*id, value, errors);
                        }
                    }
                }
                HirStmt::Mem { .. } => {
                    self.check_memory_decl(stmt, errors)?;
                }
                HirStmt::Reg {
                    id,
                    name,
                    ty,
                    reset,
                    span,
                    ..
                } => {
                    Self::record_recoverable(
                        errors,
                        self.record_decl_local_binding(name, *id, *span, BindingKind::Local),
                    );
                    if let Some(ty) = ty
                        && let Some(explicit_ty) = Self::record_recoverable(
                            errors,
                            self.type_from_mir_type_ref(self.current_owner()?, ty),
                        )
                    {
                        Self::record_recoverable(
                            errors,
                            self.record_decl_local_type(name, *id, *span, explicit_ty),
                        );
                    }
                    if let Some(reset) = reset {
                        if let Some(domain) = &reset.domain {
                            self.check_hardware_value_expr(domain, errors)?;
                            let actual = self.infer_expr_type(self.current_owner()?, domain);
                            if !matches!(actual, crate::tir::TirType::Reset { .. }) {
                                errors.push(CompileError::lowering_at(
                                    crate::TirError::UnsafeResetDrive {
                                        expected: "Reset".into(),
                                        actual: actual.label(),
                                    },
                                    domain.span(),
                                ));
                            }
                        }
                        self.check_hardware_value_expr(&reset.value, errors)?;
                        self.check_local_value(*id, &reset.value, errors);
                    }
                }
                HirStmt::Next { name, value, span } => {
                    let local = env.visible.get(name).and_then(|id| self.hir.local(*id));
                    let ty = local
                        .filter(|l| matches!(l.kind, HirLocalKind::Reg))
                        .and_then(|l| self.binding_types.get(&super::BindingRef::Local(l.id)))
                        .and_then(|id| self.type_table.get(*id));
                    if let Some(ty) = ty.filter(|ty| !matches!(ty, TirType::Unknown)) {
                        Self::record_recoverable(errors, self.check_hardware_type(ty, value));
                    } else if !local.is_some_and(|l| matches!(l.kind, HirLocalKind::Mem)) {
                        errors.push(CompileError::driver_error(
                            crate::DriverError::NextTargetIsNotReg { name: name.clone() },
                            *span,
                        ));
                    }
                    if local.is_some_and(|l| matches!(l.kind, HirLocalKind::Mem)) {
                        errors.push(CompileError::lowering_at(
                            EirError::DirectDriveTargetIsMem { name: name.clone() },
                            *span,
                        ));
                    }
                    Self::record_recoverable(errors, self.record_phase(value, Phase::Hardware));
                    self.check_hardware_value_expr(value, errors)?;
                }
                HirStmt::Drive { target, value, .. } => {
                    self.check_hardware_drive_target(target, errors)?;
                    let expected = self.infer_expr_type(self.current_owner()?, target);
                    self.check_hardware_value_expr(value, errors)?;
                    if !self.is_synchronized_reset_output(target, &expected, value) {
                        Self::record_recoverable(
                            errors,
                            self.check_hardware_type(&expected, value),
                        );
                    }
                }
                HirStmt::Assign {
                    target,
                    value,
                    span,
                } => {
                    if let Some(updated_env) = self.check_elab_assignment(
                        ElabAssignmentStmt {
                            target,
                            value,
                            span: *span,
                        },
                        &env,
                        errors,
                    )? {
                        env = updated_env;
                    } else {
                        errors.push(CompileError::lowering_at(
                            EirError::IllegalHardwareStatement,
                            *span,
                        ));
                    }
                }
                HirStmt::Expr(expr) => {
                    Self::record_recoverable(errors, self.record_phase(expr, Phase::Hardware));
                    self.check_hardware_stmt_expr(expr, mode, errors, true)?;
                }
                _ => {}
            }
        }
        if let Some(tail) = &body.tail {
            self.check_hardware_stmt_expr(tail, mode, errors, false)?;
        }
        env.visible.clone_from(&outer_names);
        Ok(env)
    }

    fn check_let_binding_expr(
        &mut self,
        expr: &HirBodyExpr,
        env: &TirConstEnv,
        mode: HardwareBlockMode,
        errors: &mut Vec<CompileError>,
    ) -> Result<(), CompileError> {
        match &expr.node {
            HirExprNode::Place { callee, args, .. } => {
                self.check_hardware_place_expr(callee, args, mode, errors)
            }
            HirExprNode::For {
                id,
                name,
                range,
                body,
                ..
            } => self.check_place_collection_expr(
                PlaceCollectionCheck {
                    id: *id,
                    binding_name: name,
                    mode,
                    range,
                    body,
                    span: expr.span(),
                    env,
                },
                errors,
            ),
            _ => self.check_hardware_value_expr(expr, errors),
        }
    }

    fn check_place_collection_expr(
        &mut self,
        request: PlaceCollectionCheck<'_>,
        errors: &mut Vec<CompileError>,
    ) -> Result<(), CompileError> {
        Self::record_recoverable(errors, self.record_phase(request.range, Phase::Const));
        let loop_id = Self::record_recoverable(
            errors,
            self.record_decl_local_binding(
                request.binding_name,
                request.id,
                request.span,
                BindingKind::Const,
            ),
        );
        let loop_env = if let Some(loop_id) = loop_id {
            request
                .env
                .with_local_binding(loop_id, TirConstKind::Nat, None)
        } else {
            request.env.clone()
        };
        let mut body = request.body.clone();
        let tail = body.tail.take();
        let mode = match request.env.const_range_bounds(request.range, self) {
            Some((start, end)) if start < end => request.mode,
            _ => HardwareBlockMode::Control,
        };
        self.check_hardware_block(&body, &loop_env, mode, errors)?;
        match tail.as_deref().map(|expr| &expr.node) {
            Some(HirExprNode::Place { callee, args, .. }) => {
                self.check_hardware_place_expr(callee, args, mode, errors)?;
            }
            Some(_) | None => {
                errors.push(CompileError::lowering_at(
                    EirError::UnsupportedHardwareValueExpression,
                    request.span,
                ));
            }
        }
        Ok(())
    }

    fn check_signal_initializer_expr(
        &mut self,
        expr: &HirBodyExpr,
        mode: HardwareBlockMode,
        errors: &mut Vec<CompileError>,
    ) -> Result<(), CompileError> {
        match &expr.node {
            HirExprNode::Place { callee, args, .. } => {
                self.check_hardware_place_expr(callee, args, mode, errors)
            }
            _ => self.check_hardware_value_expr(expr, errors),
        }
    }

    fn check_hardware_stmt_expr(
        &mut self,
        expr: &HirBodyExpr,
        mode: HardwareBlockMode,
        errors: &mut Vec<CompileError>,
        allow_stmt_builtins: bool,
    ) -> Result<(), CompileError> {
        if let HirExprNode::CompileError { message } = &expr.node {
            // Control blocks with unresolved predicates still lower to
            // generate-time checks. A selected branch fails immediately.
            if mode == HardwareBlockMode::Normal {
                let message = match &message.node {
                    HirExprNode::Str(text) => text.clone(),
                    _ => "static condition failed".into(),
                };
                errors.push(CompileError::lowering_at(
                    crate::TirError::CompileTimeFailure { message },
                    expr.span(),
                ));
            }
            return Ok(());
        }
        if let HirExprNode::Place { callee, args, .. } = &expr.node {
            return self.check_hardware_place_expr(callee, args, mode, errors);
        }
        if self.memory_builtin(expr).is_some() {
            return self.check_memory_call(expr, errors);
        }
        if self.is_runtime_error_builtin_call(expr) {
            if !allow_stmt_builtins {
                errors.push(CompileError::lowering_at(
                    EirError::RuntimeErrorStatementOnly,
                    expr.span(),
                ));
                return Ok(());
            }
            return self.check_runtime_error_stmt_expr(expr, errors);
        }
        if let Some(kind) = self.clocked_message_builtin(expr) {
            if !allow_stmt_builtins {
                errors.push(CompileError::lowering_at(
                    if kind == BuiltinIntrinsic::Log {
                        EirError::LogStatementOnly
                    } else {
                        EirError::AssertionStatementOnly
                    },
                    expr.span(),
                ));
                return Ok(());
            }
            return self.check_clocked_message(expr, kind, errors);
        }
        self.check_hardware_value_expr(expr, errors)
    }

    fn is_runtime_error_builtin_call(&self, expr: &HirBodyExpr) -> bool {
        let HirExprNode::Call { callee, .. } = &expr.node else {
            return false;
        };
        matches!(
            BuiltinResolver::new(&self.hir, self.current_owner).resolve_call_callee(callee),
            Some(BuiltinIntrinsic::Error)
        )
    }

    fn clocked_message_builtin(&self, expr: &HirBodyExpr) -> Option<BuiltinIntrinsic> {
        let HirExprNode::Call { callee, .. } = &expr.node else {
            return None;
        };
        BuiltinResolver::new(&self.hir, self.current_owner)
            .resolve_call_callee(callee)
            .filter(|kind| matches!(kind, BuiltinIntrinsic::Assert | BuiltinIntrinsic::Log))
    }

    fn check_runtime_error_stmt_expr(
        &mut self,
        expr: &HirBodyExpr,
        errors: &mut Vec<CompileError>,
    ) -> Result<(), CompileError> {
        let HirExprNode::Call { args, .. } = &expr.node else {
            return Ok(());
        };
        if args.len() != 1 || args[0].name.is_some() {
            errors.push(CompileError::lowering_at(
                EirError::RuntimeErrorRequiresSingleMessage,
                expr.span(),
            ));
            for arg in args {
                self.check_hardware_value_expr(&arg.value, errors)?;
            }
            return Ok(());
        }
        self.check_hardware_value_expr(&args[0].value, errors)
    }

    pub(super) fn check_hardware_drive_target(
        &mut self,
        target: &HirBodyExpr,
        errors: &mut Vec<CompileError>,
    ) -> Result<(), CompileError> {
        self.check_place_expr(target, errors)?;
        if self.root_has_kind(target, |k| matches!(k, HirLocalKind::Mem)) {
            errors.push(CompileError::lowering_at(
                EirError::DirectDriveTargetIsMem {
                    name: self.expr_name(target).unwrap_or_default(),
                },
                target.span(),
            ));
        }
        if let Some(name) = self.reg_drive_root_name(target) {
            errors.push(CompileError::lowering_at(
                EirError::ContinuousDriveTargetIsReg { name },
                target.span(),
            ));
        }
        Ok(())
    }

    fn reg_drive_root_name(&self, expr: &HirBodyExpr) -> Option<String> {
        let owner = self.current_owner?;
        let mut current = expr;
        loop {
            match &current.node {
                HirExprNode::Ident(name) => {
                    let Ok(Some(HirResolution::Local(id))) =
                        self.hir.expr_resolution(owner, current)
                    else {
                        return None;
                    };
                    let local = self.hir.locals().get(id.get())?;
                    return matches!(local.kind, HirLocalKind::Reg).then(|| name.clone());
                }
                HirExprNode::Field { base, .. } | HirExprNode::Index { base, .. } => {
                    current = base;
                }
                HirExprNode::Group(base) => current = base,
                _ => return None,
            }
        }
    }
}
