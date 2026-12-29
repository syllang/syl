//! Bind cell arguments in the same order for port types and inline bodies.
use super::super::connections::BoundCall;
use super::{EirBuilder, Env};
use crate::{
    const_eval::ConstValue,
    eir::{EirBinaryOp, EirExpr, EirItem, EirParamBind},
    mir::{MirBinaryOp, MirConstExpr, MirTypeRef},
    program::{ElabExpr, ElabExprNode, ElabSignatureGenericParam},
};
use syl_hir::DefId;

impl<C: crate::const_eval::ConstValueElaborator + ?Sized> EirBuilder<'_, C> {
    // TIR restricts placeholders to defaulted value parameters. Honor a
    // real binding named "_" in the same scope as the explicit arguments.
    fn explicit_cell_arg(
        &self,
        arg: Option<&MirTypeRef>,
        generic: &ElabSignatureGenericParam,
        caller: &Env,
    ) -> Option<MirTypeRef> {
        let arg = arg?;
        if matches!(arg.path(), Some([name]) if name == "_")
            && generic.default.is_some()
            && !caller
                .var("_")
                .is_some_and(|v| matches!(v.ty.path_name(), Some("nat" | "bool")))
            && caller
                .owner
                .and_then(|owner| self.program.resolve_def_id(owner, "_"))
                .is_none()
        {
            return None;
        }
        if matches!(
            generic.kind.as_ref().and_then(MirTypeRef::path_name),
            Some("nat" | "bool")
        ) {
            return Some(self.fold_value_arg(arg, caller));
        }
        Some(self.canonicalize_callsite_type(caller.owner, &arg.subst(&caller.type_replacements)))
    }

    fn fold_value_arg(&self, arg: &MirTypeRef, caller: &Env) -> MirTypeRef {
        // A bound name belongs to the outer caller. Substituting it again
        // could capture an unrelated parameter of the inlined cell.
        if let Some([name]) = arg.path()
            && let Some(actual) = caller.type_replacements.get(name)
        {
            return actual.clone();
        }
        if arg.type_name() == Some("bits_of")
            && let Some([packed]) = arg.args()
            && matches!(packed.type_name(), Some("UInt" | "SInt" | "Bits"))
            && let Some([width]) = packed.args()
        {
            return self.fold_value_arg(width, caller);
        }
        // Resolve each operand of min(N, PACKAGE_CONST) in the caller.
        if let Some(op) = arg.type_name().and_then(syl_hir::math::NatBuiltin::resolve)
            && let (Some(base), Some(args)) = (arg.generic_base(), arg.args())
        {
            let args: Vec<_> = args
                .iter()
                .map(|a| self.fold_value_arg(a, caller))
                .collect();
            if let Some(values) = args
                .iter()
                .map(|a| a.path_name()?.parse::<u64>().ok())
                .collect::<Option<Vec<_>>>()
                && let Some(n) = op.evaluate(&values)
            {
                let value = if op == syl_hir::math::NatBuiltin::IsPow2 {
                    (n != 0).to_string()
                } else {
                    n.to_string()
                };
                return MirTypeRef::path_type(vec![value], arg.span());
            }
            return MirTypeRef::generic_type(base.clone(), args, arg.span());
        }
        let actual =
            self.canonicalize_callsite_type(caller.owner, &arg.subst(&caller.type_replacements));
        let value = match arg.path() {
            Some([name]) => caller.var(name).map(|v| v.code.clone()),
            _ => None,
        }
        .unwrap_or_else(|| self.type_arg_value(caller.owner, &actual));
        let replacement = match value {
            EirExpr::Bool(b) => Some(b.to_string()),
            EirExpr::Ident(name) => {
                return MirTypeRef::nat_expression(MirConstExpr::ident_expr(name, arg.span()));
            }
            _ => Self::eval_local_nat_expr(&value, &Env::default()).map(|n| n.to_string()),
        };
        if let Some(name) = replacement {
            return MirTypeRef::path_type(vec![name], arg.span());
        }
        if actual.type_name() == Some("bits_of") {
            if let Some(width) = Self::layout_expr(&value, arg.span()) {
                return MirTypeRef::nat_expression(width);
            }
            self.constant_error.borrow_mut().get_or_insert_with(|| {
                crate::CompileError::lowering_at(
                    crate::EirError::InvalidElaborationExpression,
                    arg.span(),
                )
            });
        }
        actual
    }

    // Packing concatenates fields and repeats elements. Keep those
    // additions and multiplications intact in a dependent width.
    fn layout_expr(value: &EirExpr, span: syl_span::Span) -> Option<MirConstExpr> {
        match value {
            EirExpr::Int(n) => Some(MirConstExpr::nat(*n, span)),
            EirExpr::Ident(name) if name.chars().all(|c| c.is_alphanumeric() || c == '_') => {
                Some(MirConstExpr::ident_expr(name.clone(), span))
            }
            EirExpr::Call { name, args } if name == "$clog2" => MirConstExpr::nat_builtin(
                "clog2",
                args.iter()
                    .map(|a| Self::layout_expr(a, span))
                    .collect::<Option<_>>()?,
                span,
            ),
            EirExpr::Mux {
                cond,
                then_value,
                else_value,
            } => {
                let EirExpr::Binary { op, left, right } = cond.as_ref() else {
                    return None;
                };
                if left != then_value || right != else_value {
                    return None;
                }
                let name = match op {
                    EirBinaryOp::Lt => "min",
                    EirBinaryOp::Gt => "max",
                    _ => return None,
                };
                MirConstExpr::nat_builtin(
                    name,
                    vec![
                        Self::layout_expr(left, span)?,
                        Self::layout_expr(right, span)?,
                    ],
                    span,
                )
            }
            EirExpr::Binary { op, left, right } => {
                let op = match op {
                    EirBinaryOp::Add => MirBinaryOp::Add,
                    EirBinaryOp::Sub => MirBinaryOp::Sub,
                    EirBinaryOp::Mul => MirBinaryOp::Mul,
                    EirBinaryOp::Div => MirBinaryOp::Div,
                    EirBinaryOp::Rem => MirBinaryOp::Rem,
                    EirBinaryOp::Shl => MirBinaryOp::Shl,
                    EirBinaryOp::Shr => MirBinaryOp::Shr,
                    EirBinaryOp::AShr => MirBinaryOp::AShr,
                    _ => return None,
                };
                Some(MirConstExpr::binary_expr(
                    op,
                    Self::layout_expr(left, span)?,
                    Self::layout_expr(right, span)?,
                    span,
                ))
            }
            _ => None,
        }
    }

    fn actual_param(
        &self,
        generic: &ElabSignatureGenericParam,
        arg: &MirTypeRef,
        env: &Env,
    ) -> EirParamBind {
        let Some(kind) = &generic.kind else {
            return EirParamBind::new(
                format!("{}_WIDTH", generic.name),
                self.width(env.owner, arg),
            );
        };
        let value = if matches!(kind.path_name(), Some("nat" | "bool")) {
            self.type_value(env.owner, arg)
        } else {
            self.type_value_in_env(env.owner, arg, env)
        };
        EirParamBind::new(&generic.name, value)
    }

    fn type_value_in_env(&self, owner: Option<DefId>, ty: &MirTypeRef, env: &Env) -> String {
        if let Some(name) = ty.path_name()
            && let Some(var) = env.var(name)
            && !var.software_local
            && let Some(value) = self.const_value_for_var(name, var, env)
        {
            return match value {
                ConstValue::Nat(value) => value.to_string(),
                ConstValue::Bool(value) => value.to_string(),
                ConstValue::Unknown(_) => name.to_string(),
                _ => name.to_string(),
            };
        }
        if let Some(EirExpr::Str(text)) = ty.path_name().and_then(|n| env.var(n)).map(|v| &v.code) {
            return format!("{text:?}");
        }
        self.type_value(owner, ty)
    }

    fn capture_parameter(
        callee: &ElabExpr,
        caller: &mut Env,
        items: &mut Vec<EirItem>,
        generic: &ElabSignatureGenericParam,
        value: EirExpr,
    ) -> String {
        let name = caller.wire_label(&format!("syl_param_{}", generic.name), callee.span());
        items.push(EirItem::StaticParam {
            name: name.clone(),
            value,
            origin: caller.origin(callee.span()).with_field(&generic.name),
        });
        caller.reserve_physical_name(&name);
        caller.declare_static_name(&name);
        name
    }

    // Evaluate each actual and default once. The result wire, port
    // connections and an inline body all use the same captured names.
    pub(in crate::eir::build) fn bind_call_generics(
        &self,
        callee: &ElabExpr,
        caller: &mut Env,
        items: &mut Vec<EirItem>,
    ) -> BoundCall {
        let Some(def) = self.callee_def_from_elab(callee, caller) else {
            return BoundCall::default();
        };
        let Some(callable) = self.program.callable_by_def(def) else {
            return BoundCall::default();
        };
        let mut bound = BoundCall::default();
        let env = &mut bound.env;
        env.owner = Some(def);
        let args = match &callee.node {
            ElabExprNode::GenericApp { args, .. } => args.as_slice(),
            _ => &[],
        };
        for (idx, generic) in callable.generics().iter().enumerate() {
            let mut actual = self.explicit_cell_arg(args.get(idx), generic, caller);
            // An explicit expression must also regain its natural value
            // width before use in hardware, just like a computed default.
            if let Some(arg) = &actual
                && generic.kind.as_ref().and_then(MirTypeRef::path_name) == Some("nat")
                && (arg.args().is_some() || arg.nat_expr().is_some_and(|e| e.ident().is_none()))
            {
                let value = self.type_arg_value(caller.owner, arg);
                if !matches!(
                    value,
                    EirExpr::Int(_) | EirExpr::Bool(_) | EirExpr::Ident(_)
                ) {
                    let name = Self::capture_parameter(callee, caller, items, generic, value);
                    actual = Some(MirTypeRef::nat_expression(MirConstExpr::ident_expr(
                        name,
                        arg.span(),
                    )));
                }
            }
            if let Some(arg) = &actual {
                if !self.is_domain_param(generic) {
                    bound.params.push(self.actual_param(generic, arg, caller));
                }
                env.type_replacements
                    .insert(generic.name.clone(), arg.clone());
            }
            let Some(kind) = &generic.kind else { continue };
            if !matches!(kind.path_name(), Some("nat" | "bool")) {
                continue;
            }
            let value = if let Some(arg) = actual {
                self.type_arg_value(caller.owner, &arg)
            } else if let Some(default) = &generic.default {
                let value = self.parameter_default(default, env, kind.path_name() == Some("nat"));
                // A selection can become constant only after the earlier
                // parameters are supplied. Never capture a caller name in
                // the callee environment while folding its selected arm.
                let value = if kind.path_name() == Some("nat")
                    && generic.nat_default.is_none()
                    && let Some(n) = Self::eval_local_nat_expr(&value, &Env::default())
                {
                    EirExpr::Int(n)
                } else {
                    value
                };
                // A series of dependent defaults is a graph, not an
                // expanded tree. Materialize each symbolic calculation
                // before declaring a wire whose width depends on it.
                let value = if !matches!(
                    value,
                    EirExpr::Int(_) | EirExpr::Bool(_) | EirExpr::Ident(_)
                ) && (generic.nat_default.is_some()
                    || kind.path_name() == Some("bool"))
                {
                    let name = Self::capture_parameter(callee, caller, items, generic, value);
                    EirExpr::ident(name)
                } else {
                    value
                };
                let literal = |s| MirTypeRef::path_type(vec![s], default.span());
                let replacement = match &value {
                    EirExpr::Int(n) => Some(literal(n.to_string())),
                    EirExpr::Bool(b) => Some(literal(b.to_string())),
                    EirExpr::Ident(name) => Some(MirTypeRef::nat_expression(
                        MirConstExpr::ident_expr(name.clone(), default.span()),
                    )),
                    _ => None,
                };
                if let Some(arg) = replacement {
                    env.type_replacements.insert(generic.name.clone(), arg);
                } else if kind.path_name() == Some("nat") {
                    self.constant_error.borrow_mut().get_or_insert_with(|| {
                        crate::CompileError::lowering_at(
                            crate::TirError::TypeMismatch {
                                expected: format!(
                                    "a concrete or arithmetic default for {}",
                                    generic.name
                                ),
                                actual: "unresolved parameter expression".into(),
                            },
                            default.span(),
                        )
                    });
                }
                value
            } else {
                EirExpr::ident(&generic.name)
            };
            env.insert(&generic.name, value, kind.clone());
        }
        bound
    }
}
