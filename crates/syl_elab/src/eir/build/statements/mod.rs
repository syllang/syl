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
    CompileError, ConstEvalError, EirError,
    const_eval::ConstValue,
    eir::{EirExpr, EirItem, EirPlace, EirSignalActivity},
    mir::MirTypeRef,
    program::{ElabBlock, ElabExpr, ElabExprNode, ElabStmt},
};
use next::{Branch, Update, Updates};
use software_locals::BindVarRequest;
use syl_span::Span;

use super::{
    EirBuilder, Env, NumberingValue, connections::InstanceEmitRequest, connections::ViewSignalSpec,
};

impl<'a, C> EirBuilder<'a, C>
where
    C: crate::const_eval::ConstValueElaborator + ?Sized,
{
    fn annotate(attrs: &[syl_hir::HirAttribute], mut items: Vec<EirItem>) -> Vec<EirItem> {
        for item in &mut items {
            if let EirItem::Signal { origin, .. } | EirItem::Storage { origin, .. } = item {
                *origin = origin.clone().with_attrs(attrs)
            }
        }
        items
    }
    pub(super) fn emit_body(
        &self,
        body: &ElabBlock,
        env: &mut Env,
    ) -> Result<Vec<EirItem>, CompileError> {
        env.reserve_declarations(body);
        let mut outer = Updates::default();
        let items = self.emit_block(body, env, &mut outer)?;
        outer.ensure_bound()?;
        Ok(items)
    }

    fn emit_block(
        &self,
        body: &ElabBlock,
        env: &mut Env,
        outer: &mut Updates,
    ) -> Result<Vec<EirItem>, CompileError> {
        let mut updates = Updates::default();
        env.enter_scope(body);
        if !env.expansion_stack.is_empty() {
            self.predeclare_cell_locals(body, env);
        }
        self.index_controls(body, env);
        let mut items = Vec::new();
        for stmt in &body.stmts {
            match stmt {
                ElabStmt::Next { name, value, span } => updates.record(
                    name,
                    env,
                    Update {
                        value: self.elab_expr(value, env),
                        reads: self.elab_read_places(value, env),
                        span: *span,
                    },
                )?,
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
                    ty,
                    value: Some(value),
                    ..
                } => {
                    items.extend(self.emit_let(name, ty.as_ref(), value, env)?);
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
                    attrs,
                    name,
                    ty,
                    value,
                    span,
                } => items.extend(Self::annotate(
                    attrs,
                    self.emit_signal(
                        SignalEmit {
                            name,
                            ty: ty.clone(),
                            value: value.as_ref(),
                            span: *span,
                        },
                        env,
                    )?,
                )),
                ElabStmt::Mem { .. } => items.extend(self.emit_mem(stmt, env)?),
                ElabStmt::Reg {
                    attrs,
                    name,
                    ty,
                    reset,
                    span,
                } => items.extend(Self::annotate(
                    attrs,
                    self.emit_reg(
                        RegEmit {
                            name,
                            ty: ty.clone(),
                            reset: reset.as_ref(),
                            span: *span,
                        },
                        env,
                    )?,
                )),
                ElabStmt::Drive {
                    target,
                    value,
                    span,
                } => items.extend(self.emit_drive(target, value, *span, env)?),
                ElabStmt::Expr(expr) => {
                    items.extend(self.emit_expr_stmt(expr, env, true)?);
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
                    &mut updates,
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
            items.extend(self.emit_expr_stmt(tail, env, false)?);
        }
        updates.bind(body, env, &mut items, outer)?;
        Ok(items)
    }

    fn emit_signal(
        &self,
        request: SignalEmit<'_>,
        env: &mut Env,
    ) -> Result<Vec<EirItem>, CompileError> {
        let (mut items, binding) = match request.value.map(|value| &value.node) {
            Some(ElabExprNode::Place { callee, .. }) => self.capture_call(callee, env),
            _ => Default::default(),
        };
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
                        binding,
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
            origin: env
                .origin(request.span)
                .with_field(request.name)
                .with_layout(self.packed_layout(env.owner, &ty)),
        });
        // Initializers read the previous binding, including when it has the
        // same spelling as the new declaration.
        if let Some(value) = request.value {
            if let ElabExprNode::Place {
                callee,
                args,
                inplace,
            } = &value.node
            {
                items.extend(self.emit_instance(InstanceEmitRequest {
                    binding,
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
                    rhs: self.drive_value(value, Some(&ty), env)?,
                    reads: self.elab_read_places(value, env),
                    origin: env.origin(value.span()),
                });
            }
        }
        env.insert(request.name, EirExpr::ident(physical_name), ty);
        if let Some(source) = request.value.and_then(ElabExpr::wire_name) {
            env.record_control_alias(request.name, source, self);
        }
        Ok(items)
    }

    fn emit_const(
        &self,
        request: ConstEmit<'_>,
        env: &mut Env,
    ) -> Result<Vec<EirItem>, CompileError> {
        if let Some((code, ty, word)) =
            self.hardware_constant(request.value, request.ty.as_ref(), env)
        {
            env.insert_hardware_constant(request.name, code, ty, word);
            return Ok(Vec::new());
        }
        let ty = request
            .ty
            .unwrap_or_else(|| MirTypeRef::path_type(vec!["nat".to_string()], request.span));
        let physical_name = env.local_name(request.name);
        let expression = self.elab_static_expr(request.value, env, ty.path_name() == Some("nat"));
        if let EirExpr::Str(text) = expression {
            env.insert(request.name, EirExpr::Str(text), ty);
            return Ok(Vec::new());
        }
        let regular_value = self.elab_const_value(request.value, env)?;
        // Selection may have skipped an arm that reads a hardware port.
        // Such an expression still cannot initialize a constant.
        if !self.elab_read_places(request.value, env).is_empty() {
            return Err(CompileError::lowering_at(
                ConstEvalError::InvalidElaborationExpression,
                request.value.span(),
            ));
        }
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
        // Inlined localparams have a physical scope prefix. Widths and
        // explicit generic arguments must use the same name as the value.
        let replacement = match &code {
            EirExpr::Int(n) => Some(n.to_string()),
            EirExpr::Ident(name) if name != request.name => Some(name.clone()),
            _ => None,
        };
        if let Some(name) = replacement {
            env.type_replacements.insert(
                request.name.into(),
                MirTypeRef::path_type(vec![name], request.span),
            );
        }
        env.insert_with_numbering(request.name, code, ty, numbering_value);
        if matches!(regular_value, ConstValue::Unknown(_))
            && !matches!(effective_value, ConstValue::Nat(_) | ConstValue::Bool(_))
        {
            env.declare_static_name(&physical_name);
            Ok(vec![EirItem::StaticParam {
                name: physical_name,
                value: expression,
                origin: env.origin(request.span),
            }])
        } else {
            Ok(Vec::new())
        }
    }

    fn emit_if(
        &self,
        request: IfEmit<'_>,
        env: &mut Env,
        updates: &mut Updates,
    ) -> Result<Vec<EirItem>, CompileError> {
        let resolved_cond = if let Some(value) = Self::local_const_bool(request.cond, env) {
            Some(value)
        } else {
            self.elab_const_bool(request.cond, env)?
        };
        match resolved_cond {
            Some(true) => {
                let mut then_env = env.clone();
                let items = self.emit_block(request.then_block, &mut then_env, updates)?;
                env.reserve_flattened(&then_env);
                self.sync_visible_software_locals(&then_env, env);
                return Ok(items);
            }
            Some(false) => {
                if let Some(block) = request.else_block {
                    let mut else_env = env.clone();
                    let items = self.emit_block(block, &mut else_env, updates)?;
                    env.reserve_flattened(&else_env);
                    self.sync_visible_software_locals(&else_env, env);
                    return Ok(items);
                }
                return Ok(Vec::new());
            }
            None => {}
        }
        let mut then_env = env.clone();
        let mut yes = Branch::default();
        let mut no = Branch::default();
        then_env.deferred_guards = true;
        yes.items = self.emit_block(request.then_block, &mut then_env, &mut yes.updates)?;
        let else_env = if let Some(block) = request.else_block {
            let mut else_env = env.clone();
            else_env.deferred_guards = true;
            no.items = self.emit_block(block, &mut else_env, &mut no.updates)?;
            Some(else_env)
        } else {
            None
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
        let mut items = self.export_nexts([&mut yes, &mut no], env, request.span)?;
        updates.merge_if(&symbolic_cond, request.span, (yes.updates, no.updates))?;
        if !yes.items.is_empty() || !no.items.is_empty() {
            items.push(EirItem::SymbolicStaticIf {
                cond: symbolic_cond,
                label: env.generate_label("gen_if"),
                then_items: yes.items,
                else_items: no.items,
                origin: env.origin(request.span),
            });
        }
        Ok(items)
    }

    fn emit_let(
        &self,
        name: &str,
        ty: Option<&MirTypeRef>,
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
            _ => {
                let (code, ty) = self.let_value(value, ty, env);
                env.insert(name, code, ty);
                Ok(Vec::new())
            }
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
        loop_env.prefix = Some(local_name.clone());
        self.emit_for(
            ForEmit {
                binding: Some(if env.unrolled {
                    &local_name
                } else {
                    binding_name
                }),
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
        let (mut items, binding) = self.capture_call(request.callee, env);
        if let Some(result_ty) = self.bound_result_type(&binding.env) {
            env.insert(
                request.name,
                EirExpr::ident(&physical_name),
                result_ty.clone(),
            );
            // The expansion already identifies its parent in the source path.
            // Preserve extra generated prefixes that distinguish unrolled copies.
            let binding = env
                .expansion_stack
                .last()
                .and_then(|frame| physical_name.strip_prefix(frame.instance()))
                .and_then(|suffix| suffix.strip_prefix('_'))
                .unwrap_or(&physical_name);
            items.extend(self.emit_result_signals(
                ViewSignalSpec {
                    binding,
                    physical_prefix: &physical_name,
                    ty: &result_ty,
                    span: request.value.span(),
                },
                env,
            ));
        }
        items.extend(self.emit_instance(InstanceEmitRequest {
            binding,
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

    fn emit_expr_stmt(
        &self,
        expr: &ElabExpr,
        env: &mut Env,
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
            let message = self.elab_expr(message, env);
            if !env.deferred_guards {
                let message = match message {
                    EirExpr::Str(text) => text,
                    _ => "static condition failed".into(),
                };
                return Err(CompileError::lowering_at(
                    crate::TirError::CompileTimeFailure { message },
                    expr.span(),
                ));
            }
            return Ok(vec![EirItem::InitialError {
                message,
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
                rhs: self.drive_value(
                    value,
                    target
                        .wire_name()
                        .and_then(|name| env.var(name))
                        .map(|var| &var.ty),
                    env,
                )?,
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
