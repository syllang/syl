use crate::{
    CompileError,
    eir::{EirExpr, EirItem},
    mir::{MirConstExpr, MirTypeRef},
    program::{ElabCallArg, ElabExpr, ElabExprNode},
};
use syl_span::Span;

use super::super::connections::{BoundCall, InstanceEmitRequest, ViewSignalSpec};
use super::{EirBuilder, Env, ExprPlaceEmit};

#[non_exhaustive]
pub(super) struct NamedExprPlaceEmit<'a> {
    pub(super) source_name: Option<&'a str>,
    pub(super) inst_name: &'a str,
    pub(super) callee: &'a ElabExpr,
    pub(super) args: &'a [ElabCallArg],
    pub(super) inplace: bool,
    pub(super) span: Span,
}

impl<'a, C> EirBuilder<'a, C>
where
    C: crate::const_eval::ConstValueElaborator + ?Sized,
{
    pub(super) fn emit_expr_place(
        &self,
        request: ExprPlaceEmit<'_>,
        env: &mut Env,
    ) -> Result<Vec<EirItem>, CompileError> {
        let inst_name = self.expr_place_inst_name(&request, env);
        self.emit_named_expr_place(
            NamedExprPlaceEmit {
                source_name: None,
                inst_name: &inst_name,
                callee: request.callee,
                args: request.args,
                inplace: request.inplace,
                span: request.span,
            },
            env,
        )
    }

    pub(super) fn emit_named_expr_place(
        &self,
        request: NamedExprPlaceEmit<'_>,
        env: &mut Env,
    ) -> Result<Vec<EirItem>, CompileError> {
        let (mut items, binding) = self.capture_call(request.callee, env);
        if let Some(result_ty) = self.bound_result_type(&binding.env) {
            let mut signal_env = env.clone();
            items.extend(self.emit_result_signals(
                ViewSignalSpec {
                    binding: request.source_name.unwrap_or(request.inst_name),
                    physical_prefix: request.inst_name,
                    ty: &result_ty,
                    span: request.span,
                },
                &mut signal_env,
            ));
        }
        items.extend(self.emit_instance(InstanceEmitRequest {
            binding,
            source_name: request.source_name,
            inst_name: request.inst_name,
            callee: request.callee,
            args: request.args,
            env,
            inplace: request.inplace,
            span: request.span,
        })?);
        Ok(items)
    }

    pub(super) fn capture_call(
        &self,
        callee: &ElabExpr,
        env: &mut Env,
    ) -> (Vec<EirItem>, BoundCall) {
        let mut items = self.capture_mutable_args(callee, env);
        let binding = self.bind_call_generics(callee, env, &mut items);
        (items, binding)
    }

    // Parameter bindings and dependent result types need an immutable
    // name for a symbolic software expression. A subsequent assignment
    // invalidates the snapshot in Env, leaving earlier instances intact.
    fn capture_mutable_args(&self, callee: &ElabExpr, env: &mut Env) -> Vec<EirItem> {
        let mut items = Vec::new();
        let ElabExprNode::GenericApp { args, .. } = &callee.node else {
            return items;
        };
        for arg in args {
            let Some([name]) = arg.path() else { continue };
            let Some(var) = env.var(name) else { continue };
            if !var.software_local
                || !matches!(var.ty.path_name(), Some("nat" | "bool"))
                || env.type_replacements.contains_key(name)
                || matches!(
                    var.code,
                    EirExpr::Ident(_) | EirExpr::Int(_) | EirExpr::Bool(_)
                )
                || Self::eval_local_nat_expr(&var.code, &Env::default()).is_some()
            {
                continue;
            }
            let physical = env.generated_binding(env.local_name(name), arg.span());
            items.push(EirItem::StaticParam {
                name: physical.clone(),
                value: var.code.clone(),
                origin: env.origin(arg.span()).with_field(name),
            });
            env.reserve_physical_name(&physical);
            env.declare_static_name(&physical);
            env.type_replacements.insert(
                name.clone(),
                MirTypeRef::nat_expression(MirConstExpr::ident_expr(physical, arg.span())),
            );
        }
        items
    }

    fn expr_place_inst_name(&self, request: &ExprPlaceEmit<'_>, env: &Env) -> String {
        let prefix = self
            .callee_ident_name(request.callee)
            .unwrap_or_else(|| "place".into());
        let leaf = env.unique_label(&prefix, request.span);
        if let Some(prefix) = env.expr_place_prefix.as_deref() {
            return format!("{prefix}_{leaf}");
        }
        if let Some(prefix) = env.prefix.as_deref() {
            return format!("{prefix}_{leaf}");
        }

        leaf
    }

    fn callee_ident_name(&self, expr: &crate::program::ElabExpr) -> Option<String> {
        match &expr.node {
            ElabExprNode::Ident(name) => Some(self.sanitize(name)),
            ElabExprNode::GenericApp { callee, .. } | ElabExprNode::Group(callee) => {
                self.callee_ident_name(callee)
            }
            _ => None,
        }
    }
}
