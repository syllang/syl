mod bounds;
mod builtins;
mod calls;
mod generic_args;
mod literals;
mod projections;
mod update;
pub(super) use calls::SymbolicConstValue;

use crate::{
    CompileError,
    const_eval::{ConstEvalEnv, ConstKind, ConstValue},
    eir::{EirBinaryOp, EirExpr, EirSelectArm, EirSelectMode, EirUnaryOp},
    program::{
        ElabDefKind, ElabExpr, ElabExprNode, ElabMatchArm, ElabNamedExpr, ElabResolution,
        ElabSelectArm,
    },
};
use std::collections::{BTreeSet, HashMap};
use syl_hir::DefId;
use syl_sema::ir::const_mir::{ConstStructFieldValue, ConstStructKind, ConstStructValue};

use super::{EirBuilder, Env, VarInfo};

impl<'a, C> EirBuilder<'a, C>
where
    C: crate::const_eval::ConstValueElaborator + ?Sized,
{
    pub(super) fn elab_const_value(
        &self,
        expr: &ElabExpr,
        env: &Env,
    ) -> Result<ConstValue, CompileError> {
        self.const_elaborator
            .elab_value(self.program, expr, &mut self.const_eval_env(env))
            .inspect_err(|error| {
                // A speculative fold must not hide resource exhaustion by
                // falling back to an unbounded hardware expression.
                if matches!(
                    error.kind(),
                    syl_sema::LoweringError::Const(crate::ConstEvalError::WordLimitExceeded { .. })
                ) {
                    self.constant_error
                        .borrow_mut()
                        .get_or_insert_with(|| error.clone());
                }
            })
    }

    pub(super) fn elab_static_expr(&self, expr: &ElabExpr, env: &Env, natural: bool) -> EirExpr {
        if !natural {
            return self.elab_expr(expr, env);
        }
        let mut scope = env.clone();
        scope.natural_arithmetic = true;
        self.elab_expr(expr, &scope)
    }

    pub(super) fn parameter_default(&self, expr: &ElabExpr, env: &Env, natural: bool) -> EirExpr {
        match self.elab_const_value(expr, env) {
            Ok(ConstValue::Nat(n)) => EirExpr::Int(n),
            Ok(ConstValue::Bool(b)) => EirExpr::Bool(b),
            Ok(ConstValue::Word(word)) if !natural => EirExpr::constant_word(&word),
            _ => self.elab_static_expr(expr, env, natural),
        }
    }

    // max(a, b) - b stays in the natural domain for every override. Skip
    // a redundant clamp when the source has already provided this bound.
    fn natural_difference(&self, left: EirExpr, right: EirExpr) -> EirExpr {
        if left == right {
            return EirExpr::Int(0);
        }
        if matches!(right, EirExpr::Int(0)) {
            return left;
        }
        let already_bounded = matches!(&left, EirExpr::Mux { cond, then_value, else_value }
            if matches!(cond.as_ref(), EirExpr::Binary { op: EirBinaryOp::Gt, left, right }
                if left==then_value && right == else_value)
                && (**then_value == right || **else_value == right));
        let bounded = if already_bounded {
            left
        } else {
            self.math_expr(syl_hir::math::NatBuiltin::Max, vec![left, right.clone()])
        };
        EirExpr::binary(EirBinaryOp::Sub, bounded, right)
    }

    pub(super) fn elab_const_bool(
        &self,
        expr: &ElabExpr,
        env: &Env,
    ) -> Result<Option<bool>, CompileError> {
        self.const_elaborator
            .elab_bool(self.program, expr, &mut self.const_eval_env(env))
    }

    pub(super) fn elab_require_const_nat(
        &self,
        expr: &ElabExpr,
        env: &Env,
        context: &str,
    ) -> Result<ConstValue, CompileError> {
        self.const_elaborator.require_elab_nat(
            self.program,
            expr,
            &mut self.const_eval_env(env),
            context,
        )
    }

    pub(in crate::eir::build) fn const_eval_env(&self, env: &Env) -> ConstEvalEnv {
        let mut out = ConstEvalEnv::with_owner(env.owner);
        for (name, var) in &env.vars {
            if let Some(value) = self.const_value_for_var(name, var, env) {
                out.bind(name.clone(), value);
            }
        }
        out
    }

    fn const_value_for_var(&self, name: &str, var: &VarInfo, env: &Env) -> Option<ConstValue> {
        if let Some(word) = &var.constant_word {
            return Some(word.clone());
        }
        let ty = self.canonicalize_const_eval_type(env.owner, &var.ty);
        let kind = self.const_elaborator.kind_for_type(&ty);
        match &var.code {
            EirExpr::Int(value) => Some(ConstValue::Nat(*value)),
            EirExpr::Bool(value) => Some(ConstValue::Bool(*value)),
            _ => {
                if var.software_local
                    && let Some(ConstKind::Struct(kind)) = kind
                    && let Some(value) = self.software_local_struct_value(name, kind, env)
                {
                    return Some(value);
                }
                kind.map(ConstValue::Unknown)
            }
        }
    }

    fn software_local_struct_value(
        &self,
        root: &str,
        kind: ConstStructKind,
        env: &Env,
    ) -> Option<ConstValue> {
        let prefix = format!("{root}.");
        let field_names = env
            .vars
            .iter()
            .filter(|(name, var)| var.software_local && name.starts_with(&prefix))
            .filter_map(|(name, _)| name[prefix.len()..].split('.').next().map(str::to_string))
            .collect::<BTreeSet<_>>();
        if field_names.is_empty() {
            return None;
        }
        let fields = field_names
            .into_iter()
            .map(|field_name| {
                let field_key = format!("{root}.{field_name}");
                let field_var = env.var(&field_key)?;
                let field_value = self.const_value_for_var(&field_key, field_var, env)?;
                Some(ConstStructFieldValue::new(field_name, field_value))
            })
            .collect::<Option<Vec<_>>>()?;
        Some(ConstValue::Struct(ConstStructValue::new(kind, fields)))
    }

    fn canonicalize_const_eval_type(
        &self,
        owner: Option<DefId>,
        ty: &crate::mir::MirTypeRef,
    ) -> crate::mir::MirTypeRef {
        let Some(owner) = owner else {
            return ty.clone();
        };
        if let Some(path) = ty.path() {
            return self.canonicalize_const_eval_path(owner, ty, path);
        }
        if let Some((len, elem)) = ty.array() {
            return crate::mir::MirTypeRef::array_type(
                len.clone(),
                self.canonicalize_const_eval_type(Some(owner), elem),
                ty.span(),
            );
        }
        if let Some((base, view)) = ty.view_select() {
            return crate::mir::MirTypeRef::view_select_type(
                self.canonicalize_const_eval_type(Some(owner), base),
                view.to_string(),
                ty.span(),
            );
        }
        if let Some(base) = ty.generic_base() {
            let args = ty
                .args()
                .unwrap_or_default()
                .iter()
                .map(|arg| self.canonicalize_const_eval_type(Some(owner), arg))
                .collect();
            return crate::mir::MirTypeRef::generic_type(
                self.canonicalize_const_eval_type(Some(owner), base),
                args,
                ty.span(),
            );
        }
        ty.clone()
    }

    fn canonicalize_const_eval_path(
        &self,
        owner: DefId,
        ty: &crate::mir::MirTypeRef,
        path: &[String],
    ) -> crate::mir::MirTypeRef {
        let def = if path.len() == 1 {
            self.program.resolve_def_id(owner, &path[0])
        } else {
            self.program.canonical_def_id(path)
        };
        let Some(def) = def else {
            return ty.clone();
        };
        let Some(canonical_path) = self.program.canonical_path(def) else {
            return ty.clone();
        };
        crate::mir::MirTypeRef::path_type(canonical_path.segments().to_vec(), ty.span())
    }
    pub(super) fn elab_ident(&self, name: &str, env: &Env) -> EirExpr {
        if let Some(var) = env.vars.get(name) {
            return var.code.clone();
        }
        let Some((def, item)) = self.const_for_name(env.owner, name) else {
            return EirExpr::ident(name);
        };
        // Same recovery as const MIR: a const that reaches itself is not a value.
        if !self.const_cycle.borrow_mut().insert(def) {
            return EirExpr::const_cycle(name);
        }
        let scope = self.type_env(Some(def));
        let value = if let Some((code, _, _)) =
            self.hardware_constant(&item.value, item.ty.as_ref(), &scope)
        {
            code
        } else {
            // A conditional that did not fold to a scalar still belongs to
            // the declaration's domain when it is emitted as an expression.
            let natural = match &item.ty {
                Some(ty) => ty.path_name() == Some("nat"),
                None => matches!(
                    self.program.expr_type(def, &item.value),
                    Some(crate::tir::TirType::Nat)
                ),
            };
            self.parameter_default(&item.value, &scope, natural)
        };
        self.const_cycle.borrow_mut().remove(&def);
        value
    }

    pub(super) fn is_signed_value(&self, expr: &ElabExpr, env: &Env) -> bool {
        if let ElabExprNode::Ident(name) = &expr.node
            && let Some(v) = env.var(name)
        {
            return v.ty.array().is_none() && v.ty.type_name() == Some("SInt");
        }
        env.owner
            .and_then(|o| self.program.expr_type(o, expr))
            .is_some_and(|ty| matches!(ty, crate::tir::TirType::SInt { .. }))
    }

    pub(super) fn hardware_binary(
        &self,
        op: EirBinaryOp,
        left: EirExpr,
        right: EirExpr,
        signed: bool,
    ) -> EirExpr {
        use EirBinaryOp::*;
        if matches!(op, AShr) || (op == Shr && signed) {
            let shifted = EirExpr::binary(AShr, EirExpr::unary(EirUnaryOp::Signed, left), right);
            return if signed {
                shifted
            } else {
                EirExpr::unary(EirUnaryOp::Unsigned, shifted)
            };
        }
        if signed
            && matches!(
                op,
                Div | Rem | Lt | LtEq | Gt | GtEq | Eq | NotEq | Add | Sub | Mul
            )
        {
            EirExpr::binary(
                op,
                EirExpr::unary(EirUnaryOp::Signed, left),
                EirExpr::unary(EirUnaryOp::Signed, right),
            )
        } else {
            EirExpr::binary(op, left, right)
        }
    }

    pub(super) fn drive_value(
        &self,
        value: &ElabExpr,
        target: Option<&crate::mir::MirTypeRef>,
        env: &Env,
    ) -> Result<EirExpr, CompileError> {
        let rhs = self.elab_expr(value, env);
        // Large decimal literals carry a sign bit and a concatenation of wide
        // literal limbs is self-sized. Apply the destination width explicitly.
        if let ElabExprNode::Int(n) = value.node
            && n > i32::MAX as u128
            && let Some(ty) = target
        {
            let width = self.width_expr(env.owner, ty);
            let required = 128 - n.leading_zeros();
            if let Some(w) = Self::eval_local_nat_expr(&width, env)
                && w < u64::from(required)
            {
                return Err(CompileError::lowering_at(
                    crate::TirError::TypeMismatch {
                        expected: format!("literal fitting {w} bits"),
                        actual: format!("{required}-bit literal"),
                    },
                    value.span(),
                ));
            }
            return Ok(EirExpr::call("$resize", vec![width, rhs]));
        }
        Ok(rhs)
    }

    pub(super) fn elab_expr(&self, expr: &ElabExpr, env: &Env) -> EirExpr {
        match &expr.node {
            ElabExprNode::Ident(name) => self.elab_ident(name, env),
            ElabExprNode::Int(value) => EirExpr::integer(*value),
            ElabExprNode::Bool(value) => EirExpr::Bool(*value),
            ElabExprNode::Str(value) => EirExpr::Str(value.clone()),
            ElabExprNode::Unary { op, expr } => {
                let op = match op {
                    crate::mir::MirUnaryOp::Neg => EirUnaryOp::Neg,
                    crate::mir::MirUnaryOp::NotWord
                        if !matches!(
                            env.owner.and_then(|o| self.program.expr_type(o, expr)),
                            Some(crate::tir::TirType::Bit | crate::tir::TirType::Bool)
                        ) =>
                    {
                        EirUnaryOp::BitNot
                    }
                    crate::mir::MirUnaryOp::Not | crate::mir::MirUnaryOp::NotWord => {
                        EirUnaryOp::Not
                    }
                    crate::mir::MirUnaryOp::Unsupported => {
                        return EirExpr::unsupported("unsupported unary operator");
                    }
                    _ => return EirExpr::unsupported("unsupported unary operator"),
                };
                EirExpr::unary(op, self.elab_expr(expr, env))
            }
            ElabExprNode::Binary { op, left, right } => {
                if *op == crate::mir::MirBinaryOp::Sub
                    && env.natural_arithmetic
                    && env
                        .owner
                        .and_then(|owner| self.program.expr_type(owner, expr))
                        .is_none_or(|ty| matches!(ty, crate::tir::TirType::Nat))
                {
                    return self
                        .natural_difference(self.elab_expr(left, env), self.elab_expr(right, env));
                }
                let op = match op {
                    crate::mir::MirBinaryOp::OrOr => EirBinaryOp::OrOr,
                    crate::mir::MirBinaryOp::AndAnd => EirBinaryOp::AndAnd,
                    crate::mir::MirBinaryOp::Eq => EirBinaryOp::Eq,
                    crate::mir::MirBinaryOp::NotEq => EirBinaryOp::NotEq,
                    crate::mir::MirBinaryOp::Lt => EirBinaryOp::Lt,
                    crate::mir::MirBinaryOp::LtEq => EirBinaryOp::LtEq,
                    crate::mir::MirBinaryOp::Gt => EirBinaryOp::Gt,
                    crate::mir::MirBinaryOp::GtEq => EirBinaryOp::GtEq,
                    crate::mir::MirBinaryOp::Add => EirBinaryOp::Add,
                    crate::mir::MirBinaryOp::Sub => EirBinaryOp::Sub,
                    crate::mir::MirBinaryOp::Mul => EirBinaryOp::Mul,
                    crate::mir::MirBinaryOp::Div => EirBinaryOp::Div,
                    crate::mir::MirBinaryOp::Rem => EirBinaryOp::Rem,
                    crate::mir::MirBinaryOp::Shl => EirBinaryOp::Shl,
                    crate::mir::MirBinaryOp::Shr => EirBinaryOp::Shr,
                    crate::mir::MirBinaryOp::AShr => EirBinaryOp::AShr,
                    crate::mir::MirBinaryOp::BitAnd => EirBinaryOp::BitAnd,
                    crate::mir::MirBinaryOp::BitOr => EirBinaryOp::BitOr,
                    crate::mir::MirBinaryOp::BitXor => EirBinaryOp::BitXor,
                    _ => return EirExpr::unsupported("unsupported binary operator"),
                };
                self.hardware_binary(
                    op,
                    self.integer_operand(op, self.elab_expr(left, env), env, || {
                        self.operand_type(right, env)
                    }),
                    self.integer_operand(op, self.elab_expr(right, env), env, || {
                        self.operand_type(left, env)
                    }),
                    self.is_signed_value(left, env)
                        || self.is_signed_value(right, env)
                            && !matches!(op, EirBinaryOp::Shr | EirBinaryOp::Shl),
                )
            }
            ElabExprNode::Field { base, field } => self.elab_field_expr(base, field, env),
            ElabExprNode::Index { base, index } => self.elab_index_expr(base, index, env),
            ElabExprNode::Group(expr) => self.elab_expr(expr, env),
            ElabExprNode::GenericApp { callee, .. } => self.elab_expr(callee, env),
            ElabExprNode::Call { callee, args } => {
                // Preserve the result's own domain before an outer expression
                // supplies a potentially different width or signedness.
                if let Some(owner) = env.owner
                    && let Some(ElabResolution::Def(def)) =
                        self.program.expr_resolution(owner, callee)
                    && self.program.def_kind(def) == Some(ElabDefKind::Fn)
                    && let Ok(value) = self.elab_const_value(expr, env)
                {
                    match value {
                        ConstValue::Nat(n) => return EirExpr::Int(n),
                        ConstValue::Word(word) => return EirExpr::constant_word(&word),
                        _ => {}
                    }
                }
                self.elab_call_expr(callee, args, env)
            }
            ElabExprNode::Place { .. } => EirExpr::unsupported("place is not a value expression"),
            ElabExprNode::For { .. } => {
                EirExpr::unsupported("for placement is not a value expression")
            }
            ElabExprNode::Aggregate { ty, fields } => self.elab_aggregate_expr(ty, fields, env),
            ElabExprNode::Match { expr, arms } => {
                self.elab_match_expr(expr, arms, env, |v| self.elab_expr(v, env))
            }
            ElabExprNode::Select { mode, arms } => {
                self.elab_select_expr(*mode, arms, env, |v| self.elab_expr(v, env))
            }
            ElabExprNode::Block(block) => {
                let _has_tail = block.tail.is_some();
                EirExpr::unsupported("unsupported hardware value expression")
            }
            ElabExprNode::CompileError { .. }
            | ElabExprNode::Range { .. }
            | ElabExprNode::Unsupported => {
                EirExpr::unsupported("unsupported hardware value expression")
            }
        }
    }

    pub(super) fn elab_aggregate_expr(
        &self,
        ty: &crate::mir::MirTypeRef,
        fields: &[ElabNamedExpr],
        env: &Env,
    ) -> EirExpr {
        let Some(bundle) = self.bundle_for_type(env.owner, ty) else {
            return EirExpr::unsupported("aggregate type is not a known bundle");
        };
        let mut provided = HashMap::new();
        for field in fields {
            provided.entry(field.name.as_str()).or_insert(field);
        }
        let mut parts = Vec::new();
        for field in &bundle.fields {
            if let Some(value) = provided.get(field.name.as_str()) {
                parts.push(self.aggregate_part(
                    ty,
                    &field.ty,
                    self.elab_expr(&value.value, env),
                    env,
                ));
            } else {
                parts.push(EirExpr::unsupported(format!(
                    "missing aggregate field {}",
                    field.name
                )));
            }
        }
        EirExpr::Concat(parts)
    }

    pub(super) fn elab_match_expr(
        &self,
        target: &ElabExpr,
        arms: &[ElabMatchArm],
        env: &Env,
        lower_value: impl Fn(&ElabExpr) -> EirExpr,
    ) -> EirExpr {
        let target_enum_def = self.match_target_enum_def(target, env);
        let mut fallback = None;
        for arm in arms.iter().rev() {
            let value = lower_value(&arm.value);
            match &arm.pattern {
                crate::mir::MirPattern::Wildcard(_) => fallback = Some(value),
                crate::mir::MirPattern::Ident(name, _) if name == "default" => {
                    fallback = Some(value)
                }
                pattern => {
                    let cond =
                        self.elab_match_pattern_condition(target, pattern, env, target_enum_def);
                    fallback = Some(match fallback {
                        Some(next) => EirExpr::mux(cond, value, next),
                        None => value,
                    });
                }
            }
        }
        fallback.unwrap_or_else(|| EirExpr::unsupported("empty match expression"))
    }

    fn elab_match_pattern_condition(
        &self,
        target: &ElabExpr,
        pattern: &crate::mir::MirPattern,
        env: &Env,
        target_enum_def: Option<DefId>,
    ) -> EirExpr {
        EirExpr::binary(
            EirBinaryOp::Eq,
            self.elab_expr(target, env),
            self.elab_match_pattern_value(pattern, env, target_enum_def),
        )
    }

    fn elab_match_pattern_value(
        &self,
        pattern: &crate::mir::MirPattern,
        env: &Env,
        target_enum_def: Option<DefId>,
    ) -> EirExpr {
        match pattern {
            crate::mir::MirPattern::Path(path, _) => path
                .last()
                .map(|variant| {
                    if path.len() == 1 {
                        target_enum_def
                            .and_then(|enum_def| {
                                self.program.enum_variant_value_for_def(enum_def, variant)
                            })
                            .map(EirExpr::Int)
                            .unwrap_or_else(|| EirExpr::ident(variant))
                    } else {
                        env.owner
                            .and_then(|owner| self.program.enum_variant_value(owner, path))
                            .map(EirExpr::Int)
                            .unwrap_or_else(|| EirExpr::ident(variant))
                    }
                })
                .unwrap_or_else(|| EirExpr::unsupported("empty match path pattern")),
            crate::mir::MirPattern::Ident(name, _) => env
                .owner
                .and_then(|owner| self.program.enum_variant_value_by_name(Some(owner), name))
                .map(EirExpr::Int)
                .unwrap_or_else(|| EirExpr::ident(name)),
            crate::mir::MirPattern::NegativeInt(n, _) => {
                EirExpr::unary(EirUnaryOp::Neg, EirExpr::Int(*n))
            }
            crate::mir::MirPattern::Int(value, _) => EirExpr::Int(*value),
            crate::mir::MirPattern::Bool(value, _) => EirExpr::Bool(*value),
            crate::mir::MirPattern::Wildcard(_) => {
                EirExpr::unsupported("wildcard is not a condition")
            }
            crate::mir::MirPattern::Unsupported(_) => {
                EirExpr::unsupported("unsupported match pattern")
            }
            _ => EirExpr::unsupported("unsupported match pattern"),
        }
    }

    fn match_target_enum_def(&self, target: &ElabExpr, env: &Env) -> Option<DefId> {
        let owner = env.owner?;
        let def = self.program.expr_type(owner, target)?.definition()?;
        (self.program.def_kind(def) == Some(ElabDefKind::Enum)).then_some(def)
    }

    pub(super) fn elab_select_expr(
        &self,
        mode: crate::mir::MirSelectMode,
        arms: &[ElabSelectArm],
        env: &Env,
        lower_value: impl Fn(&ElabExpr) -> EirExpr,
    ) -> EirExpr {
        let mode = match mode {
            crate::mir::MirSelectMode::Priority => EirSelectMode::Priority,
            crate::mir::MirSelectMode::Unique => EirSelectMode::Unique,
            _ => return EirExpr::unsupported("unsupported select mode"),
        };
        let mut select_arms = Vec::new();
        let mut default = None;
        for arm in arms {
            let value = lower_value(&arm.value);
            match &arm.pattern.node {
                ElabExprNode::Ident(name) if name == "default" => default = Some(value),
                _ => select_arms.push(EirSelectArm::new(self.elab_expr(&arm.pattern, env), value)),
            }
        }
        default.map_or_else(
            || EirExpr::unsupported("select expression has no default arm"),
            |default| EirExpr::select(mode, select_arms, default),
        )
    }
}
