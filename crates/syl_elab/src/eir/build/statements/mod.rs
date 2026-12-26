mod assertions;
mod builtin_stmt;
pub(crate) mod for_emit;
mod format;
mod memory;
mod next;
pub(crate) mod place_emit;
pub(crate) mod request;
mod reset;
mod software_locals;

pub(crate) use request::{
    AggregateAssignEmit, ConstEmit, ExprPlaceEmit, ForEmit, IfEmit, LetPlaceEmit, RegEmit,
    SignalEmit,
};

use crate::{
    CompileError, EirError,
    const_eval::ConstValue,
    eir::{EirExpr, EirItem, EirPlace, EirSignalActivity},
    mir::MirTypeRef,
    program::{ElabBlock, ElabExpr, ElabExprNode, ElabStmt},
};
use software_locals::BindVarRequest;
use syl_span::Span;

use super::{
    EirBuilder, Env, NumberingValue, connections::InstanceEmitRequest, connections::ViewSignalSpec,
};

impl<'a, C> EirBuilder<'a, C>
where
    C: crate::const_eval::ConstValueElaborator + ?Sized,
{
    pub(super) fn emit_body(
        &self,
        body: &ElabBlock,
        env: &mut Env,
    ) -> Result<Vec<EirItem>, CompileError> {
        self.emit_body_impl(body, env, false)
    }

    fn index_controls(&self, body: &ElabBlock, env: &mut Env) {
        // Hardware wires are concurrent. Resolve control aliases even when their
        // declaration or continuous drive follows the sampling statement.
        for stmt in &body.stmts {
            if let ElabStmt::Signal {
                name, ty: Some(ty), ..
            } = stmt
            {
                let ty = self.subst_type_vars(ty, &env.type_replacements);
                if matches!(ty.type_name(), Some("Clock" | "Reset")) {
                    env.insert(name, EirExpr::ident(env.local_name(name)), ty);
                }
            }
        }
        // Let bindings are lexical. Keep their wire sources local to the
        // prepass so later bindings never leak into ordinary expression lowering.
        let mut lets = std::collections::HashMap::new();
        for stmt in &body.stmts {
            let (name, value) = match stmt {
                ElabStmt::Let {
                    name,
                    value: Some(value),
                    ..
                }
                | ElabStmt::Signal {
                    name,
                    value: Some(value),
                    ..
                } => (name.as_str(), value),
                ElabStmt::Drive { target, value, .. } if let Some(name) = target.wire_name() => {
                    (name, value)
                }
                _ => continue,
            };
            let source = value
                .wire_name()
                .and_then(|name| lets.get(name).copied().unwrap_or(Some(name)));
            if matches!(stmt, ElabStmt::Let { .. }) {
                lets.insert(name, source);
            } else if let Some(source) = source {
                env.record_control_alias(name, source, self);
            }
        }
    }

    fn emit_body_impl(
        &self,
        body: &ElabBlock,
        env: &mut Env,
        compile_error_as_sv: bool,
    ) -> Result<Vec<EirItem>, CompileError> {
        // Reserve declarations before any numbering, including declarations
        // that occur after the memory operation in the source.
        env.reserved.extend(env.vars.keys().cloned());
        for stmt in &body.stmts {
            match stmt {
                ElabStmt::Let { name, .. }
                | ElabStmt::Signal { name, .. }
                | ElabStmt::Mem { name, .. }
                | ElabStmt::Reg { name, .. }
                | ElabStmt::Const { name, .. } => {
                    env.reserved.insert(env.local_name(name));
                }
                _ => {}
            }
        }
        self.index_controls(body, env);
        let mut items = Vec::new();
        for stmt in &body.stmts {
            match stmt {
                ElabStmt::Next { .. } => {}
                ElabStmt::Const {
                    name,
                    ty,
                    value,
                    span,
                } => {
                    items.extend(self.emit_const(
                        ConstEmit {
                            name,
                            ty: ty.clone(),
                            value,
                            span: *span,
                        },
                        env,
                    )?);
                }
                ElabStmt::Let {
                    name,
                    value: Some(value),
                    ..
                } => {
                    items.extend(self.emit_let(name, value, env)?);
                }
                ElabStmt::Var {
                    id,
                    name,
                    ty,
                    value,
                    span,
                } => {
                    self.bind_var(
                        BindVarRequest {
                            id: *id,
                            name,
                            ty: ty.as_ref(),
                            value: value.as_ref(),
                            span: *span,
                        },
                        env,
                    )?;
                }
                ElabStmt::Assign {
                    target,
                    value,
                    span,
                } => {
                    self.emit_assign(target, value, *span, env)?;
                }
                ElabStmt::Let { span, .. } => {
                    return Err(CompileError::lowering_at(
                        EirError::LocalBindingLoweringUnsupported,
                        *span,
                    ));
                }
                ElabStmt::Signal {
                    name,
                    ty,
                    value,
                    span,
                } => items.extend(self.emit_signal(
                    SignalEmit {
                        name,
                        ty: ty.clone(),
                        value: value.as_ref(),
                        span: *span,
                    },
                    env,
                )?),
                ElabStmt::Mem { name, ty, span } => {
                    items.extend(self.emit_mem(name, ty, *span, env)?)
                }
                ElabStmt::Reg {
                    name,
                    ty,
                    reset,
                    span,
                } => items.extend(self.emit_reg(
                    RegEmit {
                        name,
                        ty: ty.clone(),
                        reset: reset.as_ref(),
                        span: *span,
                        body,
                    },
                    env,
                )?),
                ElabStmt::Drive {
                    target,
                    value,
                    span,
                } => items.extend(self.emit_drive(target, value, *span, env)?),
                ElabStmt::Expr(expr) => {
                    let compile_error_as_sv = compile_error_as_sv
                        || matches!(&expr.node, ElabExprNode::CompileError { .. });
                    items.extend(self.emit_expr_stmt(expr, env, compile_error_as_sv, true)?);
                }
                ElabStmt::ElabIf {
                    cond,
                    then_block,
                    else_block,
                    span,
                } => items.extend(self.emit_if(
                    IfEmit {
                        cond,
                        then_block,
                        else_block: else_block.as_ref(),
                        span: *span,
                    },
                    env,
                )?),
                ElabStmt::ElabFor {
                    name,
                    range,
                    body,
                    span,
                } => items.extend(self.emit_for(
                    ForEmit {
                        binding: None,
                        name,
                        range_expr: range,
                        body,
                        span: *span,
                    },
                    env,
                )?),
                ElabStmt::While { span } | ElabStmt::Return(span) => {
                    return Err(CompileError::lowering_at(
                        EirError::IllegalHardwareStatement,
                        *span,
                    ));
                }
                ElabStmt::Error { span } => {
                    return Err(CompileError::lowering_at(
                        EirError::InvalidElaborationExpression,
                        *span,
                    ));
                }
            }
        }
        if let Some(tail) = &body.tail {
            items.extend(self.emit_expr_stmt(tail, env, compile_error_as_sv, false)?);
        }
        Ok(items)
    }

    fn emit_signal(
        &self,
        request: SignalEmit<'_>,
        env: &mut Env,
    ) -> Result<Vec<EirItem>, CompileError> {
        let mut items = Vec::new();
        let ty = request
            .ty
            .ok_or_else(|| CompileError::lowering_at(EirError::SignalRequiresType, request.span))?;
        let ty = self.subst_type_vars(&ty, &env.type_replacements);
        let physical_name = env.local_name(request.name);
        if let Some(view_items) = self.emit_view_signals(
            ViewSignalSpec {
                binding: request.name,
                physical_prefix: &physical_name,
                ty: &ty,
                span: request.span,
            },
            env,
        ) {
            items.extend(view_items);
            if let Some(value) = request.value {
                if let ElabExprNode::Place {
                    callee,
                    args,
                    inplace,
                } = &value.node
                {
                    items.extend(self.emit_instance(InstanceEmitRequest {
                        source_name: None,
                        inst_name: &physical_name,
                        callee,
                        args,
                        env,
                        inplace: *inplace,
                        span: value.span(),
                    })?);
                } else {
                    items.push(EirItem::Drive {
                        lhs: EirPlace::Ident(physical_name.clone()),
                        rhs: self.elab_expr(value, env),
                        reads: self.elab_read_places(value, env),
                        origin: env.origin(value.span()),
                    });
                }
            }
            env.insert(request.name, EirExpr::ident(physical_name), ty);
            return Ok(items);
        }
        let width = self.width_bound(env.owner, &ty);
        items.push(EirItem::Signal {
            domain: self.port_domain(&ty),
            width,
            name: physical_name.clone(),
            activity: EirSignalActivity::Required,
            origin: env.origin(request.span).with_field(request.name),
        });
        env.insert(request.name, EirExpr::ident(&physical_name), ty);
        if let Some(value) = request.value {
            if let Some(source) = value.wire_name() {
                env.record_control_alias(request.name, source, self);
            }
            if let ElabExprNode::Place {
                callee,
                args,
                inplace,
            } = &value.node
            {
                items.extend(self.emit_instance(InstanceEmitRequest {
                    source_name: None,
                    inst_name: &physical_name,
                    callee,
                    args,
                    env,
                    inplace: *inplace,
                    span: value.span(),
                })?);
            } else {
                items.push(EirItem::Drive {
                    lhs: EirPlace::Ident(physical_name.clone()),
                    rhs: self.elab_expr(value, env),
                    reads: self.elab_read_places(value, env),
                    origin: env.origin(value.span()),
                });
            }
        }
        Ok(items)
    }

    fn emit_const(
        &self,
        request: ConstEmit<'_>,
        env: &mut Env,
    ) -> Result<Vec<EirItem>, CompileError> {
        let ty = request
            .ty
            .unwrap_or_else(|| MirTypeRef::path_type(vec!["nat".to_string()], request.span));
        let physical_name = env.local_name(request.name);
        if let EirExpr::Str(text) = self.elab_expr(request.value, env) {
            env.insert(request.name, EirExpr::Str(text), ty);
            return Ok(Vec::new());
        }
        let regular_value = self.elab_const_value(request.value, env)?;
        let numbering_value = Self::numbering_value_for_const_expr(request.value, env);
        let effective_value = match (&regular_value, numbering_value) {
            (ConstValue::Unknown(_), Some(numbering)) => ConstValue::Nat(numbering.value()),
            _ => regular_value.clone(),
        };
        let code = match &effective_value {
            ConstValue::Nat(value) => EirExpr::Int(*value),
            ConstValue::Bool(value) => EirExpr::Bool(*value),
            ConstValue::Unknown(_) => EirExpr::ident(&physical_name),
            _ => EirExpr::unsupported("unsupported const value"),
        };
        if let EirExpr::Int(n) = code {
            env.type_replacements.insert(
                request.name.into(),
                MirTypeRef::path_type(vec![n.to_string()], request.span),
            );
        }
        env.insert_with_numbering(request.name, code, ty, numbering_value);
        if matches!(regular_value, ConstValue::Unknown(_))
            && !matches!(effective_value, ConstValue::Nat(_) | ConstValue::Bool(_))
        {
            Ok(vec![EirItem::StaticParam {
                name: physical_name,
                value: self.elab_expr(request.value, env),
                origin: env.origin(request.span),
            }])
        } else {
            Ok(Vec::new())
        }
    }

    fn emit_reg(&self, request: RegEmit<'_>, env: &mut Env) -> Result<Vec<EirItem>, CompileError> {
        let ty = request.ty.ok_or_else(|| {
            CompileError::lowering_at(EirError::RegisterRequiresType, request.span)
        })?;
        let ty = self.subst_type_vars(&ty, &env.type_replacements);
        let physical_name = env.local_name(request.name);
        let width = self.width_bound(env.owner, &ty);
        env.insert(request.name, EirExpr::ident(&physical_name), ty);
        let (next, next_span) = self
            .next_expr(request.name, request.body, env)?
            .unwrap_or_else(|| (EirExpr::ident(&physical_name), request.span));
        let mut reads = self.next_reads(request.name, request.body, env)?;
        let (clock, reset) =
            self.register_clock_reset(request.reset, request.span, env, &mut reads)?;
        Ok(vec![
            EirItem::Storage {
                width,
                name: physical_name.clone(),
                origin: env.origin(request.span).with_field(request.name),
            },
            EirItem::ClockedStorage {
                clock,
                target: EirPlace::Ident(physical_name),
                reset: reset.map(Box::new),
                next,
                reads,
                origin: env.origin(next_span),
            },
        ])
    }

    fn emit_if(&self, request: IfEmit<'_>, env: &mut Env) -> Result<Vec<EirItem>, CompileError> {
        let resolved_cond = if let Some(value) = Self::local_const_bool(request.cond, env) {
            Some(value)
        } else {
            self.elab_const_bool(request.cond, env)?
        };
        match resolved_cond {
            Some(true) => {
                let mut then_env = env.clone();
                let items = self.emit_body_impl(request.then_block, &mut then_env, false)?;
                self.sync_visible_software_locals(&then_env, env);
                return Ok(items);
            }
            Some(false) => {
                if let Some(block) = request.else_block {
                    let mut else_env = env.clone();
                    let items = self.emit_body_impl(block, &mut else_env, false)?;
                    self.sync_visible_software_locals(&else_env, env);
                    return Ok(items);
                }
                return Ok(Vec::new());
            }
            None => {}
        }
        let mut then_env = env.clone();
        let then_items = self.emit_control_body(request.then_block, &mut then_env)?;
        let (else_items, else_env) = if let Some(block) = request.else_block {
            let mut else_env = env.clone();
            let items = self.emit_control_body(block, &mut else_env)?;
            (items, Some(else_env))
        } else {
            (Vec::new(), None)
        };
        let symbolic_cond = self.symbolic_const_condition_expr(request.cond, env)?;
        if let Some(else_env) = else_env.as_ref() {
            self.merge_visible_software_locals_between_branches(
                &symbolic_cond,
                &then_env,
                else_env,
                env,
            );
        } else {
            self.merge_visible_software_locals_after_conditional_branch(
                &symbolic_cond,
                &then_env,
                env,
            );
        }
        if then_items.is_empty() && else_items.is_empty() {
            return Ok(Vec::new());
        }
        let label = env.unique_label("gen_if", request.span);
        Ok(vec![EirItem::SymbolicStaticIf {
            cond: symbolic_cond,
            label,
            then_items,
            else_items,
            origin: env.origin(request.span),
        }])
    }

    fn emit_control_body(
        &self,
        body: &ElabBlock,
        env: &mut Env,
    ) -> Result<Vec<EirItem>, CompileError> {
        let mut filtered = body.clone();
        filtered
            .stmts
            .retain(|stmt| !matches!(stmt, ElabStmt::Next { .. }));
        self.emit_body_impl(&filtered, env, true)
    }
    fn emit_let(
        &self,
        name: &str,
        value: &ElabExpr,
        env: &mut Env,
    ) -> Result<Vec<EirItem>, CompileError> {
        match &value.node {
            ElabExprNode::Place {
                callee,
                args,
                inplace,
            } => self.emit_let_place(
                LetPlaceEmit {
                    name,
                    callee,
                    args,
                    inplace: *inplace,
                    value,
                },
                env,
            ),
            ElabExprNode::For {
                name: loop_name,
                range,
                body,
            } => self.emit_for_let(name, loop_name, range, body, value.span(), env),
            _ => Ok(self.bind_let_expr(name, value, env)),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_for_let(
        &self,
        binding_name: &str,
        loop_name: &str,
        range: &ElabExpr,
        body: &ElabBlock,
        span: Span,
        env: &mut Env,
    ) -> Result<Vec<EirItem>, CompileError> {
        let local_name = env.local_name(binding_name);
        env.insert(
            binding_name,
            EirExpr::ident(&local_name),
            MirTypeRef::path_type(vec!["Bit".to_string()], span),
        );
        let mut loop_env = env.clone();
        loop_env.prefix = Some(format!("{local_name}[{loop_name}]"));
        self.emit_for(
            ForEmit {
                binding: Some(binding_name),
                name: loop_name,
                range_expr: range,
                body,
                span,
            },
            &mut loop_env,
        )
    }

    fn emit_let_place(
        &self,
        request: LetPlaceEmit<'_>,
        env: &mut Env,
    ) -> Result<Vec<EirItem>, CompileError> {
        let physical_name = env.local_name(request.name);
        let Some(result_ty) = self.callable_result_type_from_elab(request.callee, env) else {
            let items = self.emit_instance(InstanceEmitRequest {
                source_name: None,
                inst_name: &physical_name,
                callee: request.callee,
                args: request.args,
                env,
                inplace: request.inplace,
                span: request.value.span(),
            })?;
            return Ok(items);
        };
        env.insert(
            request.name,
            EirExpr::ident(&physical_name),
            result_ty.clone(),
        );
        let mut items =
            self.emit_result_signals(&physical_name, &result_ty, request.value.span(), env);
        items.extend(self.emit_instance(InstanceEmitRequest {
            source_name: None,
            inst_name: &physical_name,
            callee: request.callee,
            args: request.args,
            env,
            inplace: request.inplace,
            span: request.value.span(),
        })?);
        Ok(items)
    }

    fn bind_let_expr(&self, name: &str, value: &ElabExpr, env: &mut Env) -> Vec<EirItem> {
        env.insert(
            name,
            self.elab_expr(value, env),
            MirTypeRef::path_type(vec!["Bit".to_string()], value.span()),
        );
        Vec::new()
    }
    fn emit_expr_stmt(
        &self,
        expr: &ElabExpr,
        env: &mut Env,
        compile_error_as_sv: bool,
        allow_stmt_builtins: bool,
    ) -> Result<Vec<EirItem>, CompileError> {
        if let Some(items) = self.try_emit_memory_stmt(expr, env)? {
            return Ok(items);
        }
        if let Some(items) = self.try_emit_assert_stmt(expr, env, allow_stmt_builtins)? {
            return Ok(items);
        }
        if let ElabExprNode::Place {
            callee,
            args,
            inplace,
        } = &expr.node
        {
            return self.emit_expr_place(
                ExprPlaceEmit {
                    callee,
                    args,
                    inplace: *inplace,
                    span: expr.span(),
                },
                env,
            );
        }
        if let Some(args) = self.runtime_error_stmt_args(expr, env) {
            if !allow_stmt_builtins {
                return Err(CompileError::lowering_at(
                    EirError::RuntimeErrorStatementOnly,
                    expr.span(),
                ));
            }
            return self.emit_runtime_error_stmt(expr, args, env);
        }
        if let ElabExprNode::CompileError { message } = &expr.node {
            if !compile_error_as_sv {
                return Err(CompileError::lowering_at(
                    EirError::InvalidElaborationExpression,
                    expr.span(),
                ));
            }
            return Ok(vec![EirItem::InitialError {
                message: self.elab_expr(message, env),
                origin: env.origin(expr.span()),
            }]);
        }
        Err(CompileError::lowering_at(
            EirError::InvalidElaborationExpression,
            expr.span(),
        ))
    }

    fn emit_drive(
        &self,
        target: &ElabExpr,
        value: &ElabExpr,
        span: Span,
        env: &mut Env,
    ) -> Result<Vec<EirItem>, CompileError> {
        if let (Some(target), Some(source)) = (target.wire_name(), value.wire_name()) {
            env.record_control_alias(target, source, self);
        }
        match (&target.node, &value.node) {
            (ElabExprNode::Ident(_), ElabExprNode::Aggregate { ty, fields }) => self
                .emit_aggregate_drive(
                    AggregateAssignEmit {
                        target,
                        ty,
                        fields,
                        span,
                    },
                    env,
                ),
            _ => Ok(vec![EirItem::Drive {
                lhs: self.place_expr(target, env)?,
                rhs: self.elab_expr(value, env),
                reads: self.elab_read_places(value, env),
                origin: env.origin(span),
            }]),
        }
    }

    fn emit_aggregate_drive(
        &self,
        request: AggregateAssignEmit<'_>,
        env: &Env,
    ) -> Result<Vec<EirItem>, CompileError> {
        let mut reads = Vec::new();
        for field in request.fields {
            reads.extend(self.elab_read_places(&field.value, env));
        }
        reads.sort_by_key(EirExpr::fact_key);
        reads.dedup_by_key(|expr| expr.fact_key());
        Ok(vec![EirItem::Drive {
            lhs: self.place_expr(request.target, env)?,
            rhs: self.elab_aggregate_expr(request.ty, request.fields, env),
            reads,
            origin: env.origin(request.span),
        }])
    }

    pub(super) fn place_expr(&self, expr: &ElabExpr, env: &Env) -> Result<EirPlace, CompileError> {
        let lowered = self.elab_expr(expr, env);
        EirPlace::try_from(&lowered).map_err(|_| {
            CompileError::lowering_at(EirError::UnsupportedHardwareValueExpression, expr.span())
        })
    }

    fn numbering_value_for_const_expr(expr: &ElabExpr, env: &Env) -> Option<NumberingValue> {
        match &expr.node {
            ElabExprNode::Ident(name) => env.var(name)?.numbering_value,
            ElabExprNode::Group(inner) => Self::numbering_value_for_const_expr(inner, env),
            _ => None,
        }
    }
}
