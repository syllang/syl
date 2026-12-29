use super::*;
use crate::hir::resolve::HirResolution;

#[derive(Clone, Copy, PartialEq, Eq)]
enum ConnectionKind {
    Cell,
    Observer,
    Map,
}

struct FormalArgCheck<'a> {
    formal_owner: DefId,
    param: &'a HirSignatureParam,
    actual: &'a HirBodyExpr,
    mode: ConnectionKind,
}

impl CapabilityChecker<'_> {
    fn map_callee<'a>(
        &self,
        owner: DefId,
        callee: &'a HirBodyExpr,
    ) -> Option<(DefId, Option<&'a HirBodyExpr>)> {
        let mut root = callee;
        loop {
            match &root.node {
                HirExprNode::GenericApp { callee: inner, .. } | HirExprNode::Group(inner) => {
                    root = inner
                }
                HirExprNode::Field { base, .. } => {
                    return Some(((self.resolve_method)(owner, callee)?, Some(base)));
                }
                HirExprNode::Ident(_) => {
                    let Some(HirResolution::Def(def)) =
                        self.ctx.expr_resolution(owner, root).ok()?
                    else {
                        return None;
                    };
                    return Some((def, None));
                }
                _ => return None,
            }
        }
    }

    pub(super) fn check_call_args(
        &self,
        owner: DefId,
        expr: &HirBodyExpr,
        context: ReadCheckContext<'_>,
    ) -> Result<(), CompileError> {
        let (callee, args, placement) = match &expr.node {
            HirExprNode::Place { callee, args, .. } => (callee, args, true),
            HirExprNode::Call { callee, args } => (callee, args, false),
            _ => return Ok(()),
        };
        if self.check_memory_args(owner, callee, args, context)? {
            return Ok(());
        }
        let resolver = CallableResolver::new(self.ctx);
        let (def, name, params, mode, receiver) =
            if let Some(resolved) = resolver.resolve_callee(owner, callee) {
                let mode = if placement && self.is_observer(resolved.def)? {
                    ConnectionKind::Observer
                } else {
                    ConnectionKind::Cell
                };
                (
                    resolved.def,
                    resolved.name,
                    resolved.callable.params(),
                    mode,
                    None,
                )
            } else if let Some((def, receiver)) = self.map_callee(owner, callee)
                && let Some(map) = self.ctx.maps().get(&def)
            {
                (
                    def,
                    map.name.clone(),
                    map.params.as_slice(),
                    ConnectionKind::Map,
                    receiver,
                )
            } else {
                for arg in args {
                    self.check_read_expr(owner, &arg.value, context)?;
                    if let Some(Ok(parts)) = &arg.format
                        && self.ctx.expr_resolution(owner, callee)?.is_none()
                    {
                        for part in parts {
                            if let syl_hir::FormatPart::Capture { expr, .. } = part {
                                self.check_read_expr(owner, expr, context)?;
                            }
                        }
                    }
                }
                return Ok(());
            };
        let mut binder = ActualFormalBinder::new(params);
        for (label, actual) in receiver
            .into_iter()
            .map(|r| (None, r))
            .chain(args.iter().map(|arg| (arg.name.as_deref(), &arg.value)))
        {
            let param = binder.resolve(&name, label, actual.span())?;
            // A real binding named "_" remains a normal wire. Only an
            // unbound bare argument of a placed cell can request an open pin.
            if placement
                && mode != ConnectionKind::Map
                && matches!(&actual.node, HirExprNode::Ident(id) if id == "_")
                && self.ctx.expr_resolution(owner, actual)?.is_none()
            {
                let reason = if matches!(expr.node, HirExprNode::Place { inplace: true, .. }) {
                    Some("inplace expands the body and requires a real binding".into())
                } else {
                    self.param_caps(def, param)?.disconnect_error()
                };
                if let Some(reason) = reason {
                    return Err(crate::binding::invalid_disconnect(
                        &name,
                        param,
                        actual.span(),
                        reason,
                    ));
                }
                continue;
            }
            self.check_arg_against_formal(
                owner,
                FormalArgCheck {
                    formal_owner: def,
                    param,
                    actual,
                    mode,
                },
                context,
            )?;
        }
        // Statically inactive branches skip type checking, but still bind names
        // and arguments here, including a method's implicit receiver.
        if mode == ConnectionKind::Map
            && args.len() < params.len()
            && let Some(error) = binder.missing_arguments(&name, callee.span()).next()
        {
            return Err(error);
        }
        // Inplace expansion already requires a binding for every parameter.
        if args.len() < params.len()
            && mode != ConnectionKind::Map
            && matches!(expr.node, HirExprNode::Place { inplace: false, .. })
        {
            for param in params {
                if !binder.is_used(&param.name) && self.param_caps(def, param)?.requires_input() {
                    return Err(CompileError::lowering_with_related(
                        CapabilityError::MissingInput {
                            callable: name,
                            name: param.name.clone(),
                        },
                        callee.span(),
                        [(param.span, format!("input {} declared here", param.name))],
                    ));
                }
            }
        }
        Ok(())
    }

    fn check_arg_against_formal(
        &self,
        owner: DefId,
        check: FormalArgCheck<'_>,
        context: ReadCheckContext<'_>,
    ) -> Result<(), CompileError> {
        if let Some(caps) =
            self.view_caps(check.formal_owner, &check.param.ty, EndpointSide::Local)?
        {
            return self.check_view_arg_caps(owner, check, &caps, context);
        }
        if check.mode == ConnectionKind::Map {
            return self.check_read_expr(owner, check.actual, context);
        }
        match check.param.direction {
            HirPortDirection::In => self.check_read_expr(owner, check.actual, context),
            HirPortDirection::InOut => {
                self.check_read_expr(owner, check.actual, context)?;
                self.require_write(owner, check.actual, context.scope, context.facts)
            }
            HirPortDirection::Out => {
                self.require_write(owner, check.actual, context.scope, context.facts)
            }
            _ => self.check_read_expr(owner, check.actual, context),
        }
    }

    fn check_view_arg_caps(
        &self,
        owner: DefId,
        check: FormalArgCheck<'_>,
        caps: &FieldCaps,
        context: ReadCheckContext<'_>,
    ) -> Result<(), CompileError> {
        let FormalArgCheck { actual, mode, .. } = check;
        let endpoint = self.resolve_required_place(owner, actual)?;
        if endpoint.has_field() {
            return Err(CompileError::lowering_at(
                CapabilityError::UnsupportedHardwareValueExpression,
                actual.span(),
            ));
        }
        self.check_projection_base(owner, actual, context)?;
        for field in caps.readable_fields() {
            let place = endpoint.field_place(field);
            if mode == ConnectionKind::Observer && context.scope.can_observe_driven_field(&place) {
                context.facts.require_known_field(&place)?;
            } else {
                self.require_read_place(&place, context.scope, context.facts)?;
            }
        }
        // A map is a pure expression. Its view parameters describe which
        // fields may be read, never a connection that can drive a field.
        if mode != ConnectionKind::Map {
            for field in caps.drivable_fields() {
                self.require_write_place(
                    &endpoint.field_place(field),
                    context.scope,
                    context.facts,
                )?;
            }
        }
        Ok(())
    }
}
