use crate::{
    CompileError, TirError,
    hir::resolve::HirResolution,
    hir::view::HirDesignViewExt,
    hir::{HirBlock, HirBodyExpr, HirExprNode},
    tir::{
        BindingKind, HardwareBlockMode, Phase, TirType, TypePhaseChecker,
        consts::{TirConstEnv, TirConstKind},
    },
};
use syl_hir::{LocalId, MirTypeRef};
use syl_span::Span;

#[derive(Clone, Copy)]
pub(super) struct ElabForLoop<'a> {
    pub(super) id: Option<LocalId>,
    pub(super) name: &'a str,
    pub(super) span: Span,
}

pub(super) struct HardwareCheckContext<'a> {
    pub(super) env: &'a TirConstEnv,
    pub(super) mode: HardwareBlockMode,
    pub(super) errors: &'a mut Vec<CompileError>,
}

#[derive(Clone, Copy)]
pub(super) struct ElabVarStmt<'a> {
    pub(super) id: Option<LocalId>,
    pub(super) name: &'a str,
    pub(super) ty: Option<&'a MirTypeRef>,
    pub(super) value: Option<&'a HirBodyExpr>,
    pub(super) span: Span,
}

#[derive(Clone, Copy)]
pub(super) struct ElabAssignmentStmt<'a> {
    pub(super) target: &'a HirBodyExpr,
    pub(super) value: &'a HirBodyExpr,
    pub(super) span: Span,
}

impl TypePhaseChecker {
    pub(super) fn check_elab_if(
        &mut self,
        cond: &HirBodyExpr,
        then_block: &HirBlock,
        else_block: Option<&HirBlock>,
        context: HardwareCheckContext<'_>,
    ) -> Result<TirConstEnv, CompileError> {
        Self::record_recoverable(context.errors, self.record_phase(cond, Phase::Const));
        self.check_const_initializer(cond, context.errors)?;
        Self::record_recoverable(context.errors, self.require_const_bool(cond, context.env));
        match context.env.const_bool_value(cond, self) {
            Some(true) => {
                self.check_hardware_block(then_block, context.env, context.mode, context.errors)
            }
            Some(false) => {
                if let Some(block) = else_block {
                    return self.check_hardware_block(
                        block,
                        context.env,
                        context.mode,
                        context.errors,
                    );
                }
                Ok(context.env.clone())
            }
            None => {
                let then_env = self.check_control_block(then_block, context.env, context.errors)?;
                if let Some(block) = else_block {
                    let else_env = self.check_control_block(block, context.env, context.errors)?;
                    Ok(context.env.merge_branch_mutations(&then_env, &else_env))
                } else {
                    Ok(context.env.merge_visible_mutations_from(&then_env))
                }
            }
        }
    }

    pub(super) fn check_elab_for(
        &mut self,
        loop_decl: ElabForLoop<'_>,
        range: &HirBodyExpr,
        body: &HirBlock,
        context: HardwareCheckContext<'_>,
    ) -> Result<TirConstEnv, CompileError> {
        let loop_id = Self::record_recoverable(
            context.errors,
            self.record_decl_local_binding(
                loop_decl.name,
                loop_decl.id,
                loop_decl.span,
                BindingKind::Const,
            ),
        );
        Self::record_recoverable(
            context.errors,
            self.record_decl_local_type(loop_decl.name, loop_decl.id, loop_decl.span, TirType::Nat),
        );
        Self::record_recoverable(context.errors, self.record_phase(range, Phase::Const));
        if self.check_const_initializer(range, context.errors)? {
            Self::record_recoverable(context.errors, self.require_const_range(range, context.env));
        }
        let loop_env = if let Some(loop_id) = loop_id {
            context
                .env
                .with_local_binding(loop_id, TirConstKind::Nat, None)
        } else {
            context.env.clone()
        };
        match (
            context.env.const_range_bounds(range, self),
            loop_id,
            context.mode,
        ) {
            (Some((start, end)), _, _) if start >= end => Ok(context.env.clone()),
            (Some((start, end)), Some(id), HardwareBlockMode::Normal)
                if super::iterations::checks_each_iteration(body) =>
            {
                // Record the canonical shape with a symbolic index. Concrete
                // iterations use private tables so no single lane wins.
                let prior = context.errors.len();
                self.check_control_block(body, &loop_env, context.errors)?;
                if context.errors.len() != prior {
                    return Ok(context.env.clone());
                }
                self.check_iterations(id, start..end, body, context)
            }
            (Some(_), _, _) => {
                let nested =
                    self.check_hardware_block(body, &loop_env, context.mode, context.errors)?;
                Ok(context.env.apply_visible_mutations_from(&nested))
            }
            (None, _, _) => {
                let nested = self.check_control_block(body, &loop_env, context.errors)?;
                Ok(context.env.merge_visible_mutations_from(&nested))
            }
        }
    }

    pub(super) fn check_elab_var_stmt(
        &mut self,
        stmt: ElabVarStmt<'_>,
        env: &TirConstEnv,
        errors: &mut Vec<CompileError>,
    ) -> Result<TirConstEnv, CompileError> {
        let local_id =
            self.record_decl_local_binding(stmt.name, stmt.id, stmt.span, BindingKind::Local)?;
        let explicit_ty = if let Some(ty) = stmt.ty {
            Self::record_recoverable(
                errors,
                self.type_from_mir_type_ref(self.current_owner()?, ty),
            )
        } else {
            None
        };
        if let Some(explicit_ty) = explicit_ty.clone() {
            Self::record_recoverable(
                errors,
                self.record_decl_local_type(stmt.name, Some(local_id), stmt.span, explicit_ty),
            );
        }
        if let Some(explicit_ty) = explicit_ty.clone()
            && let Some(value) = stmt.value
        {
            Self::record_recoverable(errors, self.record_expr_type(value, explicit_ty));
        }
        let scalar_kind = explicit_ty
            .as_ref()
            .and_then(tir_const_kind_for_type)
            .or_else(|| {
                explicit_ty
                    .is_none()
                    .then(|| stmt.value.and_then(|expr| env.expr_kind(expr, self)))
                    .flatten()
            });
        let struct_def = explicit_ty
            .as_ref()
            .and_then(TirType::definition)
            .filter(|def| self.hir().structs().contains_key(def))
            .or_else(|| {
                explicit_ty
                    .is_none()
                    .then(|| {
                        stmt.value
                            .and_then(|expr| env.struct_def_for_expr(expr, self))
                    })
                    .flatten()
            });
        if scalar_kind.is_none() && struct_def.is_none() {
            errors.push(CompileError::lowering_at(
                TirError::InvalidElaborationExpression,
                stmt.span,
            ));
            return Ok(env.clone());
        }
        if explicit_ty.is_none()
            && let Some(kind) = scalar_kind
        {
            Self::record_recoverable(
                errors,
                self.record_decl_local_type(
                    stmt.name,
                    Some(local_id),
                    stmt.span,
                    tir_type_for_const_kind(kind),
                ),
            );
        }
        if let Some(expr) = stmt.value {
            Self::record_recoverable(errors, self.record_phase(expr, Phase::Const));
            self.check_const_initializer(expr, errors)?;
            if let Some(kind) = scalar_kind {
                self.require_const_expr_kind(expr, env, kind, errors);
            }
        }
        if let Some(kind) = scalar_kind {
            return Ok(env.with_mutable_local(
                local_id,
                kind,
                stmt.value
                    .and_then(|expr| env.value_for_kind(kind, expr, self)),
            ));
        }
        let Some(def) = struct_def else {
            return Ok(env.clone());
        };
        if explicit_ty.is_none()
            && let Some(expr) = stmt.value
        {
            let ty = self.infer_expr_type(self.current_owner()?, expr);
            self.record_decl_local_type(stmt.name, Some(local_id), stmt.span, ty)?;
        }
        Ok(env.with_mutable_struct_local(
            local_id,
            def,
            stmt.value
                .and_then(|expr| env.struct_value_for_expr(expr, self)),
        ))
    }

    pub(super) fn check_elab_assignment(
        &mut self,
        stmt: ElabAssignmentStmt<'_>,
        env: &TirConstEnv,
        errors: &mut Vec<CompileError>,
    ) -> Result<Option<TirConstEnv>, CompileError> {
        let owner = self.current_owner()?;
        let target_local = match &stmt.target.node {
            HirExprNode::Ident(_) => self.hir.expr_resolution(owner, stmt.target),
            HirExprNode::Field { base, .. } => self.hir.expr_resolution(owner, base),
            _ => return Ok(None),
        };
        let Ok(Some(HirResolution::Local(id))) = target_local else {
            return Ok(None);
        };
        if !env.is_mutable_local(id) {
            return Ok(None);
        }
        Self::record_recoverable(errors, self.record_phase(stmt.target, Phase::Const));
        Self::record_recoverable(errors, self.record_phase(stmt.value, Phase::Const));
        self.check_const_initializer(stmt.value, errors)?;
        match &stmt.target.node {
            HirExprNode::Ident(_) => {
                let Some(kind) = env.kind_for_local(id) else {
                    return Ok(None);
                };
                self.require_const_expr_kind(stmt.value, env, kind, errors);
                Ok(Some(
                    env.assign_local(id, env.value_for_kind(kind, stmt.value, self))
                        .unwrap_or_else(|| env.clone()),
                ))
            }
            HirExprNode::Field { base: _, field } => {
                let Some(struct_def) = env.struct_def_for_local(id) else {
                    return Ok(None);
                };
                let Some(field_kind) = self
                    .hir
                    .member_field_type(struct_def, None, field)
                    .and_then(|field_ty| self.mir_type_kind(&field_ty))
                else {
                    errors.push(CompileError::lowering_at(
                        TirError::InvalidElaborationExpression,
                        stmt.span,
                    ));
                    return Ok(Some(env.clone()));
                };
                self.require_const_expr_kind(stmt.value, env, field_kind, errors);
                Ok(Some(
                    env.assign_field(id, field, env.value_for_kind(field_kind, stmt.value, self))
                        .unwrap_or_else(|| env.clone()),
                ))
            }
            _ => {
                errors.push(CompileError::lowering_at(
                    TirError::InvalidElaborationExpression,
                    stmt.span,
                ));
                Ok(Some(env.clone()))
            }
        }
    }

    fn check_control_block(
        &mut self,
        body: &HirBlock,
        env: &TirConstEnv,
        errors: &mut Vec<CompileError>,
    ) -> Result<TirConstEnv, CompileError> {
        self.check_hardware_block(body, env, HardwareBlockMode::Control, errors)
    }

    fn require_const_expr_kind(
        &self,
        expr: &HirBodyExpr,
        env: &TirConstEnv,
        kind: TirConstKind,
        errors: &mut Vec<CompileError>,
    ) {
        match kind {
            TirConstKind::Nat => {
                Self::record_recoverable(
                    errors,
                    self.require_const_nat(expr, env, "assignment value"),
                );
            }
            TirConstKind::Bool => {
                Self::record_recoverable(errors, self.require_const_bool(expr, env));
            }
        }
    }
}

fn tir_type_for_const_kind(kind: TirConstKind) -> TirType {
    match kind {
        TirConstKind::Nat => TirType::Nat,
        TirConstKind::Bool => TirType::Bool,
    }
}

fn tir_const_kind_for_type(ty: &TirType) -> Option<TirConstKind> {
    match ty {
        TirType::Nat => Some(TirConstKind::Nat),
        TirType::Bool => Some(TirConstKind::Bool),
        _ => None,
    }
}
