pub(crate) mod request;

pub(crate) use request::{
    BoundCall, CellArgBindingRequest, CellInlineRequest, InstanceEmitRequest, PortSpec,
    ResultConnectionRequest, ViewArgConnectionRequest, ViewPortSpec, ViewSignalSpec,
};

use crate::{
    CompileError, EirError,
    eir::{
        EirBinaryOp, EirBound, EirConnection, EirDirection, EirExpr, EirInstance, EirItem, EirPort,
        EirSignalActivity,
    },
    mir::{MirTypeRef, MirTypeRefExt},
    program::{
        ElabBlock, ElabCallArg, ElabCallable, ElabExpr, ElabExprNode, ElabPortDirection, ElabStmt,
        ElabViewDirection,
    },
};
use std::collections::BTreeSet;
use syl_sema::binding::ActualFormalBinder;
use syl_span::Span;

use super::{EirBuilder, Env};

/// Open ports reserve the same physical names as ordinary connections but
/// contribute no expression, read or driver to the elaborated design.
#[derive(Default)]
struct InstanceConnections {
    used: BTreeSet<String>,
    connected: Vec<EirConnection>,
    open_outputs: Vec<String>,
}

impl InstanceConnections {
    fn bind(
        &mut self,
        formal: &str,
        actual: Option<EirExpr>,
        span: Span,
    ) -> Result<(), CompileError> {
        if !self.used.insert(formal.to_owned()) {
            let error = EirError::DuplicateConnection {
                name: formal.to_owned(),
            };
            return Err(CompileError::lowering_at(error, span));
        }
        if let Some(actual) = actual {
            self.connected.push(EirConnection::new(formal, actual));
        } else {
            self.open_outputs.push(formal.to_owned());
        }
        Ok(())
    }
}

impl<'a, C> EirBuilder<'a, C>
where
    C: crate::const_eval::ConstValueElaborator + ?Sized,
{
    pub(super) fn add_port(
        &self,
        ports: &mut Vec<EirPort>,
        env: &mut Env,
        spec: PortSpec<'_>,
    ) -> Result<(), CompileError> {
        if let Some((base, view, array_len)) = spec.ty.view_shape() {
            self.add_view_ports(
                ports,
                env,
                ViewPortSpec {
                    doc: spec.doc,
                    name: spec.name,
                    base,
                    view,
                    array_len,
                    span: spec.span,
                },
            )?;
            env.insert(spec.name, EirExpr::ident(spec.name), spec.ty.clone());
            return Ok(());
        }
        let direction = match spec.dir {
            ElabPortDirection::In => EirDirection::In,
            ElabPortDirection::InOut => EirDirection::InOut,
            ElabPortDirection::Out => EirDirection::Out,
            ElabPortDirection::Unsupported => {
                return Err(CompileError::lowering_at(
                    EirError::UnsupportedHardwareValueExpression,
                    spec.span,
                ));
            }
        };
        let width = self.width_bound(env.owner, spec.ty);
        ports.push(
            EirPort::new(
                direction,
                width,
                spec.name,
                env.origin(spec.span)
                    .with_layout(self.packed_layout(env.owner, spec.ty)),
            )
            .with_domain(self.port_domain(spec.ty))
            .with_doc(spec.doc.map(ToOwned::to_owned)),
        );
        env.insert(spec.name, EirExpr::ident(spec.name), spec.ty.clone());
        Ok(())
    }

    fn add_view_ports(
        &self,
        ports: &mut Vec<EirPort>,
        env: &mut Env,
        spec: ViewPortSpec<'_>,
    ) -> Result<(), CompileError> {
        let interface = self
            .interface_for_type(env.owner, spec.base)
            .ok_or_else(|| {
                CompileError::lowering_at(
                    EirError::UnknownInterface {
                        name: self
                            .type_name(spec.base)
                            .unwrap_or_else(|| "<unknown>".to_string()),
                    },
                    spec.base.span(),
                )
            })?;
        let view_decl = interface
            .views
            .iter()
            .find(|decl| decl.name == *spec.view)
            .ok_or_else(|| {
                CompileError::lowering_at(
                    EirError::UnknownView {
                        name: spec.view.to_string(),
                    },
                    spec.span,
                )
            })?;
        for field in &view_decl.fields {
            let field_ty = interface
                .fields
                .iter()
                .find(|decl| decl.name == field.name)
                .map(|decl| self.subst_field_type(env.owner, spec.base, &decl.ty));
            if let Some(field_ty) = field_ty {
                let direction = match field.direction {
                    ElabViewDirection::In => EirDirection::In,
                    ElabViewDirection::InOut => EirDirection::InOut,
                    ElabViewDirection::Out => EirDirection::Out,
                    ElabViewDirection::Unsupported => {
                        return Err(CompileError::lowering_at(
                            EirError::UnsupportedHardwareValueExpression,
                            spec.span,
                        ));
                    }
                };
                let field_width = self.width_bound(env.owner, &field_ty);
                let width = spec
                    .array_len
                    .map(|len| {
                        let count = self.length_bound(env.owner, len);
                        EirBound::new(
                            format!("({})*({})", count.source(), field_width.source()),
                            EirExpr::binary(
                                EirBinaryOp::Mul,
                                count.expr().clone(),
                                field_width.expr().clone(),
                            ),
                        )
                    })
                    .unwrap_or(field_width);
                let port_name = format!("{}_{}", spec.name, field.name);
                let env_ty = if let Some(len) = spec.array_len {
                    field_ty.with_array_len(len.clone(), spec.span)
                } else {
                    field_ty
                };
                env.insert(
                    format!("{}.{}", spec.name, field.name),
                    EirExpr::ident(&port_name),
                    env_ty.clone(),
                );
                env.insert(&port_name, EirExpr::ident(&port_name), env_ty.clone());
                let mut port = EirPort::new(
                    direction,
                    width,
                    port_name,
                    env.origin(spec.span).with_layout(self.packed_view_layout(
                        env.owner,
                        &env_ty,
                        spec.array_len.is_some(),
                    )),
                )
                .with_domain(self.port_domain(&env_ty))
                .with_doc(spec.doc.map(ToOwned::to_owned));
                port.source_name = Some(format!("{}.{}", spec.name, field.name));
                ports.push(port);
            }
        }
        Ok(())
    }

    pub(super) fn emit_result_signals(
        &self,
        spec: ViewSignalSpec<'_>,
        env: &mut Env,
    ) -> Vec<EirItem> {
        let ViewSignalSpec {
            binding,
            physical_prefix,
            ty,
            span,
            ..
        } = spec;
        self.emit_view_signals(spec, env).unwrap_or_else(|| {
            let mut origin = env.origin(span);
            if binding != physical_prefix {
                origin = origin.with_field(binding);
            }
            vec![EirItem::Signal {
                domain: self.port_domain(ty),
                width: self.width_bound(env.owner, ty),
                name: physical_prefix.to_owned(),
                activity: EirSignalActivity::Optional,
                origin: origin.with_layout(self.packed_layout(env.owner, ty)),
            }]
        })
    }

    pub(super) fn emit_view_signals(
        &self,
        spec: ViewSignalSpec<'_>,
        env: &mut Env,
    ) -> Option<Vec<EirItem>> {
        let mut items = Vec::new();
        if let Some((base, view, array_len)) = spec.ty.view_shape()
            && let Some(interface) = self.interface_for_type(env.owner, base)
            && let Some(view_decl) = interface.views.iter().find(|decl| decl.name == *view)
        {
            for field in &view_decl.fields {
                if let Some(field_ty) = self.view_field_type(env.owner, spec.ty, &field.name) {
                    let signal_name =
                        env.allocate_view_wire(spec.physical_prefix, &field.name, spec.span);
                    let width = self.width_bound(env.owner, &field_ty);
                    items.push(EirItem::Signal {
                        domain: self.port_domain(&field_ty),
                        width,
                        name: signal_name.clone(),
                        activity: match field.direction {
                            ElabViewDirection::Out => EirSignalActivity::Required,
                            ElabViewDirection::In | ElabViewDirection::InOut => {
                                EirSignalActivity::Optional
                            }
                            ElabViewDirection::Unsupported => EirSignalActivity::Optional,
                        },
                        origin: env
                            .origin(spec.span)
                            .with_field(format!("{}.{}", spec.binding, field.name))
                            .with_layout(self.packed_view_layout(
                                env.owner,
                                &field_ty,
                                array_len.is_some(),
                            )),
                    });
                    if let Some(local) = spec.local {
                        env.insert(&signal_name, EirExpr::ident(&signal_name), field_ty.clone());
                        env.insert(
                            format!("{local}.{}", field.name),
                            EirExpr::ident(signal_name),
                            field_ty,
                        );
                    }
                }
            }
            return Some(items);
        }
        None
    }

    pub(super) fn emit_instance(
        &self,
        request: InstanceEmitRequest<'_>,
    ) -> Result<Vec<EirItem>, CompileError> {
        let (callable_def, callable_name, callable) =
            self.callable_from_elab(request.callee, request.env)?;
        if request.inplace {
            let item = match callable {
                ElabCallable::Cell(item) => item,
                ElabCallable::Extern(_) => {
                    return Err(CompileError::lowering_at(
                        crate::EirError::InplaceOnExternCell {
                            name: callable_name.to_string(),
                        },
                        request.span,
                    ));
                }
            };
            if let Some(root) = item.attrs.iter().find(|a| a.name == "assembly") {
                return Err(CompileError::lowering_with_related(
                    crate::TirError::InvalidAssembly {
                        reason: format!("use place for assembly root {callable_name}"),
                    },
                    request.span,
                    [(root.span, "assembly boundary".into())],
                ));
            }
            if !item.cdc_crossings.is_empty() {
                return Err(CompileError::lowering_at(
                    EirError::InplaceOnCdcSyncCell {
                        name: callable_name.to_string(),
                    },
                    request.span,
                ));
            }
            return self.emit_cell_inline(CellInlineRequest {
                generic_env: &request.binding.env,
                source_name: request.source_name,
                callable_def,
                inst_name: request.inst_name,
                callable_name: &callable_name,
                item,
                callee: request.callee,
                args: request.args,
                caller_env: request.env,
            });
        }
        let preferred = self.sanitize(&format!("{}_inst", request.inst_name));
        let safe_name = request.env.instance_label(preferred, request.span);
        let params = request.binding.params;
        let replacements = &request.binding.env.type_replacements;
        let mut conns = InstanceConnections::default();
        let formals: Vec<_> = callable
            .params()
            .iter()
            .map(|p| (p.name.clone(), p.ty.subst(replacements)))
            .collect();
        let mut binder = ActualFormalBinder::new(&formals);
        for arg in request.args {
            let formal = binder.resolve(&callable_name, arg.name.as_deref(), arg.span)?;
            let open = matches!(&arg.value.node, ElabExprNode::Ident(id) if id == "_")
                && request
                    .env
                    .owner
                    .is_some_and(|owner| self.program.expr_resolution(owner, &arg.value).is_none());
            let actual = (!open).then_some(&arg.value);
            if self.push_view_arg_connections(
                &mut conns,
                ViewArgConnectionRequest {
                    formal_owner: Some(callable_def),
                    formal: &formal.0,
                    actual,
                    span: arg.value.span(),
                    ty: &formal.1,
                    env: request.env,
                },
            )? {
                continue;
            }
            conns.bind(
                &formal.0,
                actual.map(|value| self.elab_expr(value, request.env)),
                arg.span,
            )?;
        }
        if let Some(result) = self.callable_result_for(callable_def) {
            let result_ty = result.ty.subst(replacements);
            self.push_result_connections(
                &mut conns,
                ResultConnectionRequest {
                    env: request.env,
                    formal_owner: Some(callable_def),
                    formal: &result.name,
                    actual: request.inst_name,
                    ty: &result_ty,
                    span: result.span,
                },
            )?;
        }
        let target = self.canonical_path(callable_def, &callable_name);
        let mut origin = request.env.origin(request.span);
        origin.field = request.source_name.map(str::to_owned);
        Ok(vec![EirItem::Instance(
            EirInstance::new(
                callable_name,
                params,
                safe_name,
                request.source_name.unwrap_or(request.inst_name),
                conns.connected,
                origin,
            )
            .with_open_outputs(conns.open_outputs)
            .with_target_canonical_path(target),
        )])
    }

    fn emit_cell_inline(
        &self,
        request: CellInlineRequest<'_>,
    ) -> Result<Vec<EirItem>, CompileError> {
        let call_span = self.call_span(request.callee, request.args);
        let physical = self.sanitize(request.inst_name);
        let mut cell_env = request.caller_env.inline_scope(&physical);
        cell_env.owner = Some(request.callable_def);
        let binding = request.source_name.unwrap_or_else(|| {
            request
                .caller_env
                .prefix
                .as_deref()
                .filter(|prefix| !request.caller_env.unrolled && !prefix.is_empty())
                .and_then(|prefix| request.inst_name.strip_prefix(prefix))
                .and_then(|suffix| suffix.strip_prefix('_'))
                .unwrap_or(request.inst_name)
        });
        cell_env.push_expansion(request.callable_name, physical, call_span, binding.into());
        cell_env.type_replacements = request.generic_env.type_replacements.clone();
        for (name, value) in &request.generic_env.vars {
            cell_env.insert(name, value.code.clone(), value.ty.clone());
        }
        self.bind_cell_args(&request, &mut cell_env)?;
        if let Some(result) = &request.item.result {
            let result_ty = result.ty.subst(&cell_env.type_replacements);
            self.bind_cell_result(&request, &result.name, &result_ty, &mut cell_env);
        }
        let items = self.emit_body(&request.item.body, &mut cell_env)?;
        request.caller_env.reserve_inline_wires(cell_env);
        Ok(vec![EirItem::CellExpansion(
            crate::eir::EirCellExpansion::new(request.callable_name, request.inst_name, items),
        )])
    }

    fn call_span(&self, callee: &ElabExpr, args: &[ElabCallArg]) -> Span {
        args.iter()
            .fold(callee.span(), |span, arg| span.join(arg.span))
    }

    // Resolve concurrent references only after the block's physical names have
    // been assigned. Nested blocks receive their own bindings on scope entry.
    pub(super) fn predeclare_cell_locals(&self, body: &ElabBlock, env: &mut Env) {
        for stmt in &body.stmts {
            if let ElabStmt::Signal {
                name, ty: Some(ty), ..
            }
            | ElabStmt::Reg {
                name, ty: Some(ty), ..
            } = stmt
                && env.var(name).is_none()
            {
                let ty = self.subst_type_vars(ty, &env.type_replacements);
                env.insert(name, EirExpr::ident(env.local_name(name)), ty);
            }
        }
    }

    fn bind_cell_args(
        &self,
        request: &CellInlineRequest<'_>,
        cell_env: &mut Env,
    ) -> Result<(), CompileError> {
        // The caller's type names were resolved while binding the call.
        // Reinterpreting raw actuals here could bind them to a different
        // definition or to a shadowing parameter in the inlined cell.
        let formals: Vec<_> = request
            .item
            .params
            .iter()
            .map(|param| {
                (
                    param.name.clone(),
                    param.ty.subst(&cell_env.type_replacements),
                )
            })
            .collect();
        let mut binder = ActualFormalBinder::new(&formals);
        for arg in request.args {
            let formal = binder.resolve(request.callable_name, arg.name.as_deref(), arg.span)?;
            self.bind_cell_arg(
                CellArgBindingRequest {
                    formal: &formal.0,
                    ty: &formal.1,
                    actual: &arg.value,
                    caller_env: request.caller_env,
                },
                cell_env,
            )?;
        }
        for param in &request.item.params {
            if !binder.is_used(&param.name) {
                return Err(CompileError::lowering_at(
                    EirError::UnknownParameter {
                        name: param.name.clone(),
                        callable: request.callable_name.to_string(),
                    },
                    param.span,
                ));
            }
        }
        Ok(())
    }

    fn bind_cell_arg(
        &self,
        request: CellArgBindingRequest<'_>,
        cell_env: &mut Env,
    ) -> Result<(), CompileError> {
        cell_env.insert(
            request.formal,
            self.elab_expr(request.actual, request.caller_env),
            request.ty.clone(),
        );
        if let Some((base, view, _)) = request.ty.view_shape()
            && let Some(interface) = self.interface_for_type(cell_env.owner, base)
            && let Some(view_decl) = interface.views.iter().find(|decl| decl.name == *view)
        {
            for field in &view_decl.fields {
                if let Some(field_ty) =
                    self.view_field_type(cell_env.owner, request.ty, &field.name)
                {
                    cell_env.insert(
                        format!("{}.{}", request.formal, field.name),
                        self.elab_actual_view_field(
                            request.actual,
                            &field.name,
                            request.caller_env,
                        ),
                        field_ty,
                    );
                }
            }
        }
        Ok(())
    }

    fn bind_cell_result(
        &self,
        request: &CellInlineRequest<'_>,
        formal: &str,
        ty: &MirTypeRef,
        cell_env: &mut Env,
    ) {
        cell_env.insert(formal, EirExpr::ident(request.inst_name), ty.clone());
        if let Some((base, view, _)) = ty.view_shape()
            && let Some(interface) = self.interface_for_type(cell_env.owner, base)
            && let Some(view_decl) = interface.views.iter().find(|decl| decl.name == *view)
        {
            for field in &view_decl.fields {
                if let Some(field_ty) = self.view_field_type(cell_env.owner, ty, &field.name) {
                    let wire = request.caller_env.view_wire(request.inst_name, &field.name);
                    cell_env.reserve_physical_name(&wire);
                    cell_env.insert(
                        format!("{formal}.{}", field.name),
                        EirExpr::ident(wire),
                        field_ty,
                    );
                }
            }
        }
    }

    fn push_view_arg_connections(
        &self,
        conns: &mut InstanceConnections,
        request: ViewArgConnectionRequest<'_>,
    ) -> Result<bool, CompileError> {
        let Some((base, view, _)) = request.ty.view_shape() else {
            return Ok(false);
        };
        let Some(interface) = self.interface_for_type(request.formal_owner, base) else {
            return Ok(false);
        };
        let Some(view_decl) = interface.views.iter().find(|decl| decl.name == *view) else {
            return Ok(false);
        };
        for field in &view_decl.fields {
            conns.bind(
                &format!("{}_{}", request.formal, field.name),
                request
                    .actual
                    .map(|actual| self.elab_actual_view_field(actual, &field.name, request.env)),
                request.span,
            )?;
        }
        Ok(true)
    }

    fn push_result_connections(
        &self,
        conns: &mut InstanceConnections,
        request: ResultConnectionRequest<'_>,
    ) -> Result<(), CompileError> {
        if let Some((base, view, _)) = request.ty.view_shape()
            && let Some(interface) = self.interface_for_type(request.formal_owner, base)
            && let Some(view_decl) = interface.views.iter().find(|decl| decl.name == *view)
        {
            for field in &view_decl.fields {
                conns.bind(
                    &format!("{}_{}", request.formal, field.name),
                    Some(EirExpr::ident(
                        request.env.view_wire(request.actual, &field.name),
                    )),
                    request.span,
                )?;
            }
            return Ok(());
        }
        conns.bind(
            request.formal,
            Some(EirExpr::ident(request.actual)),
            request.span,
        )
    }
}
