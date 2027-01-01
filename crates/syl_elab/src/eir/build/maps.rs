use crate::{
    eir::{EirBinaryOp, EirExpr, EirSelectArm, EirSelectMode, EirUnaryOp},
    map_ir::{
        MapArg, MapBinaryOp, MapExpr, MapFunction, MapGenericArg, MapMatchArm, MapNamedExpr,
        MapPattern, MapSelectArm, MapTypeRef, MapUnaryOp,
    },
    mir::{MirTypeRef, MirTypeRefExt},
    program::{ElabCallArg, ElabDefKind, ElabExpr, ElabExprNode, ElabResolution},
};
use std::collections::HashMap;
use syl_hir::DefId;
use syl_sema::binding::ActualFormalBinder;

use super::{EirBuilder, Env, types::MapTypeLowerer};

enum MapActual<'a> {
    Hardware(&'a ElabExpr),
    Map(&'a MapExpr),
}

struct MapArgBinding<'a> {
    map: &'a MapFunction,
    caller_env: &'a Env,
    map_env: &'a mut Env,
}

impl<'a, C> EirBuilder<'a, C>
where
    C: crate::const_eval::ConstValueElaborator + ?Sized,
{
    pub(super) fn map_call_expr_from_elab(
        &self,
        callee: &ElabExpr,
        args: &[ElabCallArg],
        env: &Env,
    ) -> EirExpr {
        let Some((map_id, _)) = self.map_callee_from_elab(callee, env) else {
            return self.unknown_call_from_elab(callee, args, env);
        };
        self.map_extension_call_expr(map_id, &self.elab_generic_type_args(callee), args, env)
    }

    pub(super) fn map_call_expr(
        &self,
        callee: DefId,
        generic_args: &[MapGenericArg],
        args: &[MapArg],
        env: &Env,
    ) -> EirExpr {
        let Some(map) = self.map_ir.get(callee) else {
            let name = self.program.def_name(callee).unwrap_or("<unknown>");
            return EirExpr::call(
                name,
                args.iter()
                    .map(|arg| self.map_expr(arg.value(), env))
                    .collect(),
            );
        };
        let mut map_env = env.map_scope(callee);
        map_env.type_replacements = self.map_generic_replacements(map, generic_args, env);
        if let Err(error) = self.bind_map_args(
            MapArgBinding {
                map,
                caller_env: env,
                map_env: &mut map_env,
            },
            args.iter()
                .map(|arg| (arg.name(), MapActual::Map(arg.value()))),
        ) {
            return EirExpr::unsupported(error.to_string());
        }
        self.inline_map(callee, || self.map_expr(map.body(), &map_env))
    }

    pub(super) fn map_extension_call_expr(
        &self,
        callee: DefId,
        generic_args: &[MapGenericArg],
        args: &[ElabCallArg],
        env: &Env,
    ) -> EirExpr {
        let Some(map) = self.map_ir.get(callee) else {
            let name = self.program.def_name(callee).unwrap_or("<unknown>");
            return EirExpr::call(
                name,
                args.iter()
                    .map(|arg| self.elab_expr(&arg.value, env))
                    .collect(),
            );
        };
        let mut map_env = env.map_scope(callee);
        map_env.type_replacements = self.map_generic_replacements(map, generic_args, env);
        if let Err(error) = self.bind_map_args(
            MapArgBinding {
                map,
                caller_env: env,
                map_env: &mut map_env,
            },
            args.iter()
                .map(|arg| (arg.name.as_deref(), MapActual::Hardware(&arg.value))),
        ) {
            return EirExpr::unsupported(error.to_string());
        }
        self.inline_map(callee, || self.map_expr(map.body(), &map_env))
    }

    pub(super) fn map_callee_from_elab(
        &self,
        callee: &ElabExpr,
        env: &Env,
    ) -> Option<(DefId, String)> {
        let owner = env.owner?;
        let root = self.elab_callee_root(callee)?;
        let Some(ElabResolution::Def(def)) = self.program.expr_resolution(owner, root) else {
            return None;
        };
        if self.program.def_kind(def) != Some(ElabDefKind::Map) {
            return None;
        }
        let name = self.program.def_name(def)?.to_string();
        Some((def, name))
    }

    fn unknown_call_from_elab(
        &self,
        callee: &ElabExpr,
        args: &[ElabCallArg],
        env: &Env,
    ) -> EirExpr {
        let Some(name) = self.elab_expr_name(callee) else {
            return EirExpr::unsupported("call callee is not a name");
        };
        EirExpr::call(
            name,
            args.iter()
                .map(|arg| self.elab_expr(&arg.value, env))
                .collect(),
        )
    }

    fn bind_map_args<'b>(
        &self,
        request: MapArgBinding<'_>,
        actuals: impl Iterator<Item = (Option<&'b str>, MapActual<'b>)>,
    ) -> Result<(), crate::CompileError> {
        let MapArgBinding {
            map,
            caller_env,
            map_env,
        } = request;
        let mut type_lowerer = MapTypeLowerer::new();
        let formals: Vec<_> = map
            .params()
            .iter()
            .map(|param| {
                let ty = type_lowerer.lower_type_ref(param.ty());
                (
                    param.name().to_owned(),
                    ty.subst(&map_env.type_replacements),
                )
            })
            .collect();
        // Use the same binding order as type and capability checks. Positional
        // arguments following a named argument fill the next unused formal.
        let mut binder = ActualFormalBinder::new(&formals);
        for (label, actual) in actuals {
            let (name, ty) = binder.resolve("map", label, syl_span::Span::default())?;
            let value = match actual {
                MapActual::Hardware(expr) => self.elab_expr(expr, caller_env),
                MapActual::Map(expr) => self.map_expr(expr, caller_env),
            };
            map_env.insert(name, value, ty.clone());
            if let Some((base, view, _)) = ty.view_shape()
                && let Some(interface) = self.interface_for_type(map_env.owner, base)
                && let Some(decl) = interface.views.iter().find(|v| v.name == view)
            {
                for field in &decl.fields {
                    if let Some(field_ty) = self.view_field_type(map_env.owner, ty, &field.name) {
                        let code = match actual {
                            MapActual::Hardware(expr) => {
                                self.elab_actual_view_field(expr, &field.name, caller_env)
                            }
                            MapActual::Map(expr) => {
                                self.map_field_expr(expr, &field.name, caller_env)
                            }
                        };
                        map_env.insert(format!("{name}.{}", field.name), code, field_ty);
                    }
                }
            }
        }
        Ok(())
    }

    fn map_generic_replacements(
        &self,
        map: &MapFunction,
        args: &[MapGenericArg],
        caller: &Env,
    ) -> HashMap<String, MirTypeRef> {
        let mut lowerer = MapTypeLowerer::new();
        map.generics()
            .iter()
            .zip(args)
            .map(|(name, arg)| {
                let actual = lowerer
                    .lower_type_ref(arg.ty())
                    .subst(&caller.type_replacements);
                (
                    name.clone(),
                    self.canonicalize_callsite_type(caller.owner, &actual),
                )
            })
            .collect()
    }

    pub(super) fn elab_generic_type_args(&self, expr: &ElabExpr) -> Vec<MapGenericArg> {
        let mut current = expr;
        loop {
            match &current.node {
                ElabExprNode::GenericApp { args, .. } => {
                    return args.iter().map(MapGenericArg::from).collect();
                }
                ElabExprNode::Group(expr) => current = expr,
                _ => return Vec::new(),
            }
        }
    }

    /// A map body that reaches its own def is not a value. The guard is on the
    /// builder, so nested inlining sees the same set. A panic leaves the def
    /// marked until the builder is dropped.
    fn inline_map(&self, map_id: DefId, inline: impl FnOnce() -> EirExpr) -> EirExpr {
        if !self.map_cycle.borrow_mut().insert(map_id) {
            return EirExpr::unsupported("map cycle");
        }
        let value = inline();
        self.map_cycle.borrow_mut().remove(&map_id);
        value
    }

    fn map_signed(&self, expr: &MapExpr, env: &Env) -> bool {
        // A cast fixes the sign even if a map operand (e.g. zero) has
        // lost its width by the time it reaches the map IR.
        matches!(expr, MapExpr::BitCall { name, .. } if name == "as_sint" || name == "SInt")
            || self
                .map_value_type(expr, env)
                .is_some_and(|ty| ty.array().is_none() && ty.type_name() == Some("SInt"))
    }

    fn map_expr(&self, expr: &MapExpr, env: &Env) -> EirExpr {
        match expr {
            MapExpr::Ident(local) => env
                .vars
                .get(local.name())
                .map(|var| var.code.clone())
                .unwrap_or_else(|| self.elab_ident(local.name(), env)),
            MapExpr::Int(value) => EirExpr::integer(*value),
            MapExpr::Bool(value) => EirExpr::Bool(*value),
            MapExpr::Str(value) => EirExpr::Str(value.clone()),
            MapExpr::Unary { op, expr } => match op {
                MapUnaryOp::Neg => EirExpr::unary(EirUnaryOp::Neg, self.map_expr(expr, env)),
                MapUnaryOp::NotWord => EirExpr::unary(EirUnaryOp::BitNot, self.map_expr(expr, env)),
                MapUnaryOp::Not => EirExpr::unary(EirUnaryOp::Not, self.map_expr(expr, env)),
                MapUnaryOp::Unsupported => EirExpr::unsupported("unsupported map unary operator"),
                _ => EirExpr::unsupported("unsupported map unary operator"),
            },
            MapExpr::Binary { op, left, right } => {
                let Ok(op) = EirBinaryOp::try_from(*op) else {
                    return EirExpr::unsupported("unsupported map binary operator");
                };
                let operand_type = |expr| self.map_value_type(expr, env);
                self.hardware_binary(
                    op,
                    self.integer_operand(op, self.map_expr(left, env), env, || operand_type(right)),
                    self.integer_operand(op, self.map_expr(right, env), env, || operand_type(left)),
                    self.map_signed(left, env)
                        || (!matches!(op, EirBinaryOp::Shl | EirBinaryOp::Shr | EirBinaryOp::AShr)
                            && self.map_signed(right, env)),
                )
            }
            MapExpr::BitCall { name, .. } if name == "z" => EirExpr::high_z(),
            MapExpr::BitCall { name, .. } if name == "zero" => EirExpr::zero(),
            MapExpr::BitCall {
                name,
                generic_args,
                args,
            } => {
                let ty = generic_args.first().map(|a| {
                    MapTypeLowerer::new()
                        .lower_type_ref(a.ty())
                        .subst(&env.type_replacements)
                });
                let mut values = args
                    .iter()
                    .map(|a| self.map_expr(a.value(), env))
                    .collect::<Vec<_>>();
                if let Some(op) = syl_hir::math::NatBuiltin::resolve(name) {
                    return self.math_expr(op, values);
                }
                if name == "$part_select"
                    && let Some(value) = values.first_mut()
                {
                    self.size_part_source(value, env, || self.map_value_type(args[0].value(), env));
                }
                self.bit_builtin(
                    (name, ty.as_ref()),
                    values,
                    args.first()
                        .is_some_and(|a| self.map_signed(a.value(), env)),
                    env,
                )
            }
            MapExpr::BuiltinHighZ => EirExpr::high_z(),
            MapExpr::BuiltinZero => EirExpr::zero(),
            MapExpr::Call {
                callee,
                generic_args,
                args,
            } => self.map_call_expr(*callee, generic_args, args, env),
            MapExpr::Update { args, span } => {
                let Some((base, changes)) = args.split_first() else {
                    return EirExpr::unsupported("missing update base");
                };
                self.bundle_update(
                    *span,
                    (
                        self.map_expr(base.value(), env),
                        self.map_value_type(base.value(), env),
                    ),
                    changes
                        .iter()
                        .map(|arg| (arg.name(), self.map_expr(arg.value(), env))),
                    env,
                )
            }
            MapExpr::Aggregate { ty, fields } => self.map_aggregate_expr(ty, fields, env),
            MapExpr::Field { base, field } => self.map_field_expr(base, field, env),
            MapExpr::Index { base, index } => {
                let ty = self.map_value_type(base, env);
                let width = ty.as_ref().and_then(|ty| {
                    ty.array()
                        .map(|(_, elem)| self.width_bound(env.owner, elem))
                });
                let index_code = self.map_expr(index, env);
                let base =
                    self.index_source(self.map_expr(base, env), Some(&index_code), env, || {
                        (ty, self.map_value_type(index, env))
                    });
                self.array_index_expr(base, index_code, width)
            }
            MapExpr::Match { value, arms } => self.map_match_expr(value, arms, env),
            MapExpr::Select { mode, arms } => self.map_select_expr(*mode, arms, env),
            _ => EirExpr::unsupported("unsupported map expression"),
        }
    }

    fn map_aggregate_expr(&self, ty: &MapTypeRef, fields: &[MapNamedExpr], env: &Env) -> EirExpr {
        let ty = MapTypeLowerer::new().lower_type_ref(ty);
        let Some(bundle) = self.bundle_for_type(env.owner, &ty) else {
            return EirExpr::unsupported("map aggregate type is not a known bundle");
        };
        let mut parts = Vec::new();
        for field in &bundle.fields {
            if let Some(value) = fields.iter().find(|value| value.name() == field.name) {
                parts.push(self.aggregate_part(
                    &ty,
                    &field.ty,
                    self.map_expr(value.value(), env),
                    env,
                ));
            } else {
                parts.push(EirExpr::unsupported(format!(
                    "missing map aggregate field {}",
                    field.name
                )));
            }
        }
        EirExpr::Concat(parts)
    }

    // Map expressions do not carry HIR expression IDs. Recover the concrete
    // layout from their typed bindings, declarations and call signatures.
    fn map_value_type(&self, value: &MapExpr, env: &Env) -> Option<MirTypeRef> {
        match value {
            MapExpr::Ident(local) => Some(env.var(local.name())?.ty.clone()),
            MapExpr::Unary {
                op: MapUnaryOp::Neg | MapUnaryOp::NotWord,
                expr,
            } => self.map_value_type(expr, env),
            MapExpr::Binary { op, left, right } => {
                use MapBinaryOp::*;
                match op {
                    Shl | Shr | AShr => self.map_value_type(left, env),
                    Add | Sub | Mul | Div | Rem | BitAnd | BitOr | BitXor => self
                        .map_value_type(left, env)
                        .or_else(|| self.map_value_type(right, env)),
                    _ => None,
                }
            }
            MapExpr::BitCall {
                name,
                generic_args,
                args,
            } => self.map_conversion_type(name, generic_args, args, env),
            MapExpr::Update { args, .. } => self.map_value_type(args.first()?.value(), env),
            MapExpr::Aggregate { ty, .. } => Some(
                MapTypeLowerer::new()
                    .lower_type_ref(ty)
                    .subst(&env.type_replacements),
            ),
            MapExpr::Field { base, field } => {
                let ty = self.map_value_type(base, env)?;
                if let Some(field_ty) = self.view_field_type(env.owner, &ty, field) {
                    return Some(field_ty);
                }
                let bundle = self.bundle_for_type(env.owner, &ty)?;
                let decl = bundle.fields.iter().find(|decl| decl.name == *field)?;
                Some(self.subst_field_type(env.owner, &ty, &decl.ty))
            }
            MapExpr::Index { base, .. } => {
                let ty = self.map_value_type(base, env)?;
                if let Some((_, elem)) = ty.array() {
                    return Some(elem.clone());
                }
                matches!(ty.type_name(), Some("Bit" | "Bits" | "UInt" | "SInt"))
                    .then(|| MirTypeRef::path_type(vec!["Bit".into()], ty.span()))
            }
            MapExpr::Call {
                callee,
                generic_args,
                ..
            } => {
                let map = self.map_ir.get(*callee)?;
                let ty = self.program.map_return_types.get(callee)?;
                let ty = self.tir_to_mir_type(ty, syl_span::Span::default())?;
                Some(ty.subst(&self.map_generic_replacements(map, generic_args, env)))
            }
            MapExpr::Match { arms, .. } => arms
                .iter()
                .find_map(|arm| self.map_value_type(arm.value(), env)),
            MapExpr::Select { arms, .. } => arms
                .iter()
                .find_map(|arm| self.map_value_type(arm.value(), env)),
            _ => None,
        }
    }

    // A cast replaces the vector kind. An extension, resize or truncation
    // keeps the operand kind and replaces its width.
    fn map_conversion_type(
        &self,
        name: &str,
        generic_args: &[MapGenericArg],
        args: &[MapArg],
        env: &Env,
    ) -> Option<MirTypeRef> {
        let explicit = generic_args.first().map(|arg| {
            MapTypeLowerer::new()
                .lower_type_ref(arg.ty())
                .subst(&env.type_replacements)
        });
        let input = || self.map_value_type(args.first()?.value(), env);
        let (kind, width) = match name {
            "unpack" | "zero" | "z" => return explicit,
            "UInt" | "Bits" | "SInt" => (name, explicit?),
            "as_uint" | "as_bits" | "as_sint" | "pack" => {
                let ty = input()?;
                let span = ty.span();
                let width = MirTypeRef::generic_type(
                    MirTypeRef::path_type(vec!["bits_of".into()], span),
                    vec![ty],
                    span,
                );
                let kind = match name {
                    "as_uint" => "UInt",
                    "as_sint" => "SInt",
                    _ => "Bits",
                };
                (kind, width)
            }
            "sext" | "zext" | "truncate" | "resize" => {
                let kind = match input()?.type_name() {
                    Some("SInt") => "SInt",
                    Some("UInt") => "UInt",
                    _ => "Bits",
                };
                (kind, explicit?)
            }
            _ => return None,
        };
        let span = width.span();
        Some(MirTypeRef::generic_type(
            MirTypeRef::path_type(vec![kind.into()], span),
            vec![width],
            span,
        ))
    }

    fn map_field_expr(&self, base: &MapExpr, field: &str, env: &Env) -> EirExpr {
        if let MapExpr::Ident(local) = base
            && let Some(expr) = self.view_field_projection(local.name(), None, field, env)
        {
            return expr;
        }
        if let MapExpr::Index { base, index } = base
            && let MapExpr::Ident(local) = base.as_ref()
            && let Some(expr) = self.view_field_projection(
                local.name(),
                Some(self.map_expr(index, env)),
                field,
                env,
            )
        {
            return expr;
        }
        let base_code = self.map_expr(base, env);
        if let Some(ty) = self.map_value_type(base, env)
            && let Some(expr) = self.bundle_field_ref(env.owner, &base_code, &ty, field)
        {
            return expr;
        }
        EirExpr::unsupported(format!("unresolved map field {field}"))
    }

    fn map_match_expr(&self, target: &MapExpr, arms: &[MapMatchArm], env: &Env) -> EirExpr {
        let mut fallback = None;
        for arm in arms.iter().rev() {
            let value = self.map_expr(arm.value(), env);
            match arm.pattern() {
                MapPattern::Wildcard => fallback = Some(value),
                MapPattern::Ident(name) if name == "default" => fallback = Some(value),
                pattern => {
                    let cond = self.map_match_pattern_condition(target, pattern, env);
                    fallback = Some(match fallback {
                        Some(next) => EirExpr::mux(cond, value, next),
                        None => value,
                    });
                }
            }
        }
        fallback.unwrap_or_else(|| EirExpr::unsupported("empty map match expression"))
    }

    fn map_match_pattern_condition(
        &self,
        target: &MapExpr,
        pattern: &MapPattern,
        env: &Env,
    ) -> EirExpr {
        EirExpr::binary(
            EirBinaryOp::Eq,
            self.map_expr(target, env),
            self.map_match_pattern_value(pattern, env),
        )
    }

    fn map_match_pattern_value(&self, pattern: &MapPattern, env: &Env) -> EirExpr {
        match pattern {
            MapPattern::Path(path) => path
                .last()
                .map(|variant| {
                    env.owner
                        .and_then(|owner| self.program.enum_variant_value(owner, path))
                        .map(EirExpr::Int)
                        .unwrap_or_else(|| EirExpr::ident(variant))
                })
                .unwrap_or_else(|| EirExpr::unsupported("empty map match path pattern")),
            MapPattern::Ident(name) => env
                .owner
                .and_then(|owner| self.program.enum_variant_value_by_name(Some(owner), name))
                .map(EirExpr::Int)
                .unwrap_or_else(|| EirExpr::ident(name)),
            MapPattern::NegativeInt(n) => EirExpr::unary(EirUnaryOp::Neg, EirExpr::Int(*n)),
            MapPattern::Int(value) => EirExpr::Int(*value),
            MapPattern::Bool(value) => EirExpr::Bool(*value),
            MapPattern::Wildcard => EirExpr::unsupported("wildcard is not a condition"),
            MapPattern::Unsupported => EirExpr::unsupported("unsupported match pattern"),
            _ => EirExpr::unsupported("unsupported match pattern"),
        }
    }

    fn map_select_expr(
        &self,
        mode: crate::map_ir::MapSelectMode,
        arms: &[MapSelectArm],
        env: &Env,
    ) -> EirExpr {
        let mode = match mode {
            crate::map_ir::MapSelectMode::Priority => EirSelectMode::Priority,
            crate::map_ir::MapSelectMode::Unique => EirSelectMode::Unique,
            _ => return EirExpr::unsupported("unsupported map select mode"),
        };
        let mut select_arms = Vec::new();
        let mut default = None;
        for arm in arms {
            let value = self.map_expr(arm.value(), env);
            match arm.pattern() {
                MapExpr::Ident(local) if local.name() == "default" => default = Some(value),
                pattern => select_arms.push(EirSelectArm::new(self.map_expr(pattern, env), value)),
            }
        }
        default.map_or_else(
            || EirExpr::unsupported("map select expression has no default arm"),
            |default| EirExpr::select(mode, select_arms, default),
        )
    }
}

impl TryFrom<MapBinaryOp> for EirBinaryOp {
    type Error = ();

    fn try_from(op: MapBinaryOp) -> Result<Self, Self::Error> {
        match op {
            MapBinaryOp::OrOr => Ok(Self::OrOr),
            MapBinaryOp::AndAnd => Ok(Self::AndAnd),
            MapBinaryOp::Eq => Ok(Self::Eq),
            MapBinaryOp::NotEq => Ok(Self::NotEq),
            MapBinaryOp::Lt => Ok(Self::Lt),
            MapBinaryOp::LtEq => Ok(Self::LtEq),
            MapBinaryOp::Gt => Ok(Self::Gt),
            MapBinaryOp::GtEq => Ok(Self::GtEq),
            MapBinaryOp::Add => Ok(Self::Add),
            MapBinaryOp::Sub => Ok(Self::Sub),
            MapBinaryOp::Mul => Ok(Self::Mul),
            MapBinaryOp::Div => Ok(Self::Div),
            MapBinaryOp::Rem => Ok(Self::Rem),
            MapBinaryOp::Shl => Ok(Self::Shl),
            MapBinaryOp::Shr => Ok(Self::Shr),
            MapBinaryOp::AShr => Ok(Self::AShr),
            MapBinaryOp::BitAnd => Ok(Self::BitAnd),
            MapBinaryOp::BitOr => Ok(Self::BitOr),
            MapBinaryOp::BitXor => Ok(Self::BitXor),
            _ => Err(()),
        }
    }
}
