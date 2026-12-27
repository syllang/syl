use crate::{
    eir::{EirBinaryOp, EirBound, EirExpr},
    map_ir::{MapBinaryOp, MapConstExpr, MapTypeRef, MapUnaryOp},
    mir::{MirBinaryOp, MirConstExpr, MirConstExprFacts, MirTypeRef, MirUnaryOp},
    program::{
        ElabBundleItem, ElabConstItem, ElabDefKind, ElabEnumItem, ElabInterfaceItem, ElabProgram,
        ElabSignatureGenericParam,
    },
};
use std::collections::HashMap;
use syl_hir::DefId;

use super::{EirBuilder, Env};

#[non_exhaustive]
pub(super) struct MapTypeLowerer {
    const_expr_depth: usize,
}

impl MapTypeLowerer {
    pub(super) fn new() -> Self {
        Self {
            const_expr_depth: 0,
        }
    }

    pub(super) fn lower_type_ref(&mut self, ty: &MapTypeRef) -> MirTypeRef {
        if let Some(path) = ty.path() {
            return MirTypeRef::path_type(path.to_vec(), ty.span());
        }
        if let Some((len, elem)) = ty.array() {
            return MirTypeRef::array_type(
                self.lower_const_expr(len),
                self.lower_type_ref(elem),
                ty.span(),
            );
        }
        if let Some(base) = ty.generic_base() {
            let args = ty
                .args()
                .unwrap_or_default()
                .iter()
                .map(|arg| self.lower_type_ref(arg))
                .collect();
            return MirTypeRef::generic_type(self.lower_type_ref(base), args, ty.span());
        }
        if let Some((base, view)) = ty.view_select() {
            return MirTypeRef::view_select_type(
                self.lower_type_ref(base),
                view.to_string(),
                ty.span(),
            );
        }
        MirTypeRef::unsupported(ty.span())
    }

    fn lower_const_expr(&mut self, expr: &MapConstExpr) -> MirConstExpr {
        self.const_expr_depth = self.const_expr_depth.saturating_add(1);
        let lowered = self.lower_const_expr_inner(expr);
        self.const_expr_depth = self.const_expr_depth.saturating_sub(1);
        lowered
    }

    fn lower_const_expr_inner(&mut self, expr: &MapConstExpr) -> MirConstExpr {
        debug_assert!(self.const_expr_depth < 1024);
        if let Some(value) = expr.nat_value() {
            return MirConstExpr::nat(value, expr.span());
        }
        if let Some(value) = expr.bool_value() {
            return MirConstExpr::bool_value_expr(value, expr.span());
        }
        if let Some((op, inner)) = expr.unary() {
            let op = match op {
                MapUnaryOp::Neg => MirUnaryOp::Neg,
                MapUnaryOp::Not => MirUnaryOp::Not,
                MapUnaryOp::NotWord => MirUnaryOp::NotWord,
                MapUnaryOp::Unsupported => MirUnaryOp::Unsupported,
                _ => MirUnaryOp::Unsupported,
            };
            return MirConstExpr::unary_expr(op, self.lower_const_expr(inner), expr.span());
        }
        if let Some((op, left, right)) = expr.binary() {
            let op = match op {
                MapBinaryOp::OrOr => MirBinaryOp::OrOr,
                MapBinaryOp::AndAnd => MirBinaryOp::AndAnd,
                MapBinaryOp::Eq => MirBinaryOp::Eq,
                MapBinaryOp::NotEq => MirBinaryOp::NotEq,
                MapBinaryOp::Lt => MirBinaryOp::Lt,
                MapBinaryOp::LtEq => MirBinaryOp::LtEq,
                MapBinaryOp::Gt => MirBinaryOp::Gt,
                MapBinaryOp::GtEq => MirBinaryOp::GtEq,
                MapBinaryOp::Add => MirBinaryOp::Add,
                MapBinaryOp::Sub => MirBinaryOp::Sub,
                MapBinaryOp::Mul => MirBinaryOp::Mul,
                MapBinaryOp::Div => MirBinaryOp::Div,
                MapBinaryOp::Rem => MirBinaryOp::Rem,
                MapBinaryOp::Shl => MirBinaryOp::Shl,
                MapBinaryOp::Shr => MirBinaryOp::Shr,
                MapBinaryOp::AShr => MirBinaryOp::AShr,
                MapBinaryOp::BitAnd => MirBinaryOp::BitAnd,
                MapBinaryOp::BitOr => MirBinaryOp::BitOr,
                MapBinaryOp::BitXor => MirBinaryOp::BitXor,
                MapBinaryOp::Unsupported => MirBinaryOp::Unsupported,
                _ => MirBinaryOp::Unsupported,
            };
            return MirConstExpr::binary_expr(
                op,
                self.lower_const_expr(left),
                self.lower_const_expr(right),
                expr.span(),
            );
        }
        let name = expr
            .ident()
            .map(str::to_string)
            .unwrap_or_else(|| expr.fact_key());
        MirConstExpr::ident_expr(name, expr.span())
    }
}

impl<'a, C> EirBuilder<'a, C>
where
    C: crate::const_eval::ConstValueElaborator + ?Sized,
{
    pub(super) fn static_type_name<'b>(&self, ty: &'b MirTypeRef) -> Option<&'b str> {
        ty.type_name()
    }

    pub(super) fn first_type_arg<'b>(&self, ty: &'b MirTypeRef) -> Option<&'b MirTypeRef> {
        ty.args()?.first()
    }

    pub(super) fn subst_field_type(
        &self,
        owner: Option<DefId>,
        aggregate: &MirTypeRef,
        field_ty: &MirTypeRef,
    ) -> MirTypeRef {
        let Some(def) = self.type_def_id(owner, aggregate) else {
            return field_ty.clone();
        };
        // Field declarations resolve in the aggregate's module. Resolve
        // nominal types and constants before substituting caller arguments.
        let field = self.canonicalize_declared_type(def, field_ty);
        let Some(args) = aggregate.args() else {
            return field;
        };
        let replacements = ElabTypeDefinitionResolver::new(self.program)
            .generics(def)
            .iter()
            .zip(args)
            .map(|(param, arg)| (param.name.clone(), arg.clone()))
            .collect();
        self.subst_type_vars(&field, &replacements)
    }

    pub(super) fn width(&self, owner: Option<DefId>, ty: &MirTypeRef) -> String {
        if let Some(path) = ty.path() {
            return self.path_width(owner, ty, path);
        }
        if let Some((len, elem)) = ty.array() {
            return format!(
                "({})*({})",
                self.length_bound(owner, len).source(),
                self.width(owner, elem)
            );
        }
        if ty.view_select().is_some() {
            return "1".to_string();
        }
        if ty.args().is_some() {
            return self.generic_width(owner, ty);
        }
        "1".to_string()
    }

    pub(super) fn width_bound(&self, owner: Option<DefId>, ty: &MirTypeRef) -> EirBound {
        let mut bound = EirBound::new(self.width(owner, ty), self.width_expr(owner, ty));
        // Keep the parametric expression for simulation and RTL. Only DRC
        // uses this fallback for non-affine dimensions with known defaults.
        if let Some((len, _)) = ty.array()
            && len.builtin().is_some()
            && let Some(owner) = owner
            && let Some(cell) = self.program.callable_by_def(owner)
        {
            let mut env = Env::with_owner(owner);
            for p in cell.generics() {
                if let (Some(e), Some(t)) = (&p.default, &p.kind)
                    && let Some(n) = Self::eval_local_nat_expr(&self.elab_expr(e, &env), &env)
                {
                    env.insert(&p.name, EirExpr::Int(n), t.clone());
                }
            }
            bound.default_value = Self::eval_local_nat_expr(bound.expr(), &env);
        }
        bound
    }

    pub(super) fn width_expr(&self, owner: Option<DefId>, ty: &MirTypeRef) -> EirExpr {
        if let Some(path) = ty.path() {
            return self.path_width_expr(owner, ty, path);
        }
        if let Some((len, elem)) = ty.array() {
            return EirExpr::binary(
                EirBinaryOp::Mul,
                self.length_bound(owner, len).expr().clone(),
                self.width_expr(owner, elem),
            );
        }
        if ty.view_select().is_some() {
            return EirExpr::Int(1);
        }
        if ty.args().is_some() {
            return self.generic_width_expr(owner, ty);
        }
        EirExpr::Int(1)
    }

    pub(super) fn bundle_width(&self, owner: Option<DefId>, ty: &MirTypeRef) -> String {
        let Some(bundle) = self.bundle_for_type(owner, ty) else {
            return "1".to_string();
        };
        let parts: Vec<String> = bundle
            .fields
            .iter()
            .map(|field| self.width(owner, &self.subst_field_type(owner, ty, &field.ty)))
            .collect();
        if parts.is_empty() {
            "1".to_string()
        } else {
            parts.join(" + ")
        }
    }

    pub(super) fn bundle_width_expr(&self, owner: Option<DefId>, ty: &MirTypeRef) -> EirExpr {
        let Some(bundle) = self.bundle_for_type(owner, ty) else {
            return EirExpr::Int(1);
        };
        let mut fields = bundle.fields.iter();
        let Some(first) = fields.next() else {
            return EirExpr::Int(1);
        };
        let first_ty = self.subst_field_type(owner, ty, &first.ty);
        fields.fold(self.width_expr(owner, &first_ty), |sum, field| {
            let field_ty = self.subst_field_type(owner, ty, &field.ty);
            EirExpr::binary(EirBinaryOp::Add, sum, self.width_expr(owner, &field_ty))
        })
    }

    fn math_source(op: syl_hir::math::NatBuiltin, a: &[String]) -> String {
        match (op, a) {
            (syl_hir::math::NatBuiltin::Clog2, [n]) => format!("$clog2({n})"),
            (syl_hir::math::NatBuiltin::Pow2, [n]) => format!("(1 << ({n}))"),
            (syl_hir::math::NatBuiltin::Min | syl_hir::math::NatBuiltin::Max, [a, b]) => {
                let cmp = if op == syl_hir::math::NatBuiltin::Min {
                    "<"
                } else {
                    ">"
                };
                format!("(({a}) {cmp} ({b}) ? ({a}) : ({b}))")
            }
            _ => "0".into(),
        }
    }

    pub(super) fn type_value(&self, owner: Option<DefId>, ty: &MirTypeRef) -> String {
        if let Some(expr) = ty.nat_expr() {
            return self.dimension_bound(owner, expr, true).source().to_owned();
        }
        if let Some(args) = ty.args() {
            if ty.type_name() == Some("bits_of")
                && let [arg] = args
            {
                return self.width(owner, arg);
            }
            if let Some(op) = ty.type_name().and_then(syl_hir::math::NatBuiltin::resolve) {
                let a = args
                    .iter()
                    .map(|a| self.type_value(owner, a))
                    .collect::<Vec<_>>();
                if let Ok(ns) = a
                    .iter()
                    .map(|s| s.parse::<u64>())
                    .collect::<Result<Vec<_>, _>>()
                    && let Some(n) = op.evaluate(&ns)
                {
                    return n.to_string();
                }
                return Self::math_source(op, &a);
            }
        }
        if ty.path().is_none() {
            return self.width(owner, ty);
        }
        match self.type_value_expr(owner, ty) {
            EirExpr::Str(text) => format!("{text:?}"),
            EirExpr::Bool(b) => b.to_string(),
            EirExpr::Int(n) => n.to_string(),
            EirExpr::Ident(name) => name,
            _ => ty.path_name().unwrap_or("1").into(),
        }
    }

    pub(super) fn type_value_expr(&self, owner: Option<DefId>, ty: &MirTypeRef) -> EirExpr {
        if let Some(expr) = ty.nat_expr() {
            return self.dimension_bound(owner, expr, true).expr().clone();
        }
        if let Some(args) = ty.args() {
            if ty.type_name() == Some("bits_of")
                && let [arg] = args
            {
                return self.width_expr(owner, arg);
            }
            if let Some(op) = ty.type_name().and_then(syl_hir::math::NatBuiltin::resolve) {
                return self.math_expr(
                    op,
                    args.iter()
                        .map(|a| self.type_value_expr(owner, a))
                        .collect(),
                );
            }
        }
        let Some(name) = ty.path_name() else {
            return self.width_expr(owner, ty);
        };
        if let Ok(value) = name.parse::<u64>() {
            return EirExpr::Int(value);
        }
        if let Ok(value) = name.parse::<bool>() {
            return EirExpr::Bool(value);
        }
        if let Some(def) = self.type_def_id(owner, ty)
            && let Some(item) = self.program.const_by_def(def)
        {
            // Resolve transitive references in the declaration's package.
            let env = self.type_env(Some(def));
            return match self.elab_const_value(&item.value, &env) {
                Ok(crate::const_eval::ConstValue::Nat(n)) => EirExpr::Int(n),
                Ok(crate::const_eval::ConstValue::Bool(b)) => EirExpr::Bool(b),
                result => {
                    // Strings are carried by the expression IR. A failed or
                    // unresolved numeric constant must never become SV text.
                    if let value @ EirExpr::Str(_) = self.elab_expr(&item.value, &env) {
                        return value;
                    }
                    let error = result.err().unwrap_or_else(|| {
                        crate::CompileError::lowering_at(
                            crate::ConstEvalError::InvalidElaborationExpression,
                            item.value.span(),
                        )
                    });
                    self.constant_error.borrow_mut().get_or_insert(error);
                    EirExpr::unsupported("unresolved type argument")
                }
            };
        }
        EirExpr::ident(name)
    }

    pub(super) fn const_for_name(
        &self,
        owner: Option<DefId>,
        name: &str,
    ) -> Option<&ElabConstItem> {
        let def = self.program.resolve_def_id(owner?, name)?;
        self.program.const_by_def(def)
    }

    pub(super) fn type_env(&self, owner: Option<DefId>) -> Env {
        match owner {
            Some(owner) => Env::with_owner(owner),
            None => Env::default(),
        }
    }

    pub(super) fn canonicalize_callsite_type(
        &self,
        owner: Option<DefId>,
        ty: &MirTypeRef,
    ) -> MirTypeRef {
        owner
            .map(|owner| self.canonicalize_type_for_owner(owner, ty, true))
            .unwrap_or_else(|| ty.clone())
    }

    pub(super) fn type_name(&self, ty: &MirTypeRef) -> Option<String> {
        ty.type_name().map(str::to_string)
    }

    pub(super) fn subst_type_vars(
        &self,
        ty: &MirTypeRef,
        replacements: &HashMap<String, MirTypeRef>,
    ) -> MirTypeRef {
        ty.subst(replacements)
    }

    pub(super) fn type_arg_value(&self, owner: Option<DefId>, ty: &MirTypeRef) -> EirExpr {
        self.type_value_expr(owner, ty)
    }

    pub(super) fn length_bound(&self, owner: Option<DefId>, len: &MirConstExpr) -> EirBound {
        self.dimension_bound(owner, len, false)
    }

    // The driver checker treats an array's non-affine length as one
    // dimension. A specialized value argument must keep its operations,
    // since its value is recalculated from caller parameters.
    fn dimension_bound(
        &self,
        owner: Option<DefId>,
        len: &MirConstExpr,
        value_arg: bool,
    ) -> EirBound {
        if let Some(n) = len.eval_nat(&|name| {
            let arg = MirTypeRef::path_type(vec![name.into()], len.span());
            let def = self.type_def_id(owner, &arg)?;
            let item = self.program.const_by_def(def)?;
            match self
                .elab_const_value(&item.value, &self.type_env(Some(def)))
                .ok()?
            {
                crate::const_eval::ConstValue::Nat(n) => Some(n),
                _ => None,
            }
        }) {
            return EirBound::new(n.to_string(), EirExpr::Int(n));
        }
        if value_arg
            && let Some((op, a, b)) = len.binary()
            && let Some(binary) = self.symbolic_binary_op(op)
        {
            let left = self.dimension_bound(owner, a, true);
            let right = self.dimension_bound(owner, b, true);
            return EirBound::new(
                format!(
                    "({} {} {})",
                    left.source(),
                    <&'static str>::from(op),
                    right.source()
                ),
                EirExpr::binary(binary, left.expr().clone(), right.expr().clone()),
            );
        }
        if let Some((name, args)) = len.builtin()
            && let Some(op) = syl_hir::math::NatBuiltin::resolve(name)
        {
            let operands = args
                .iter()
                .map(|a| self.dimension_bound(owner, a, value_arg))
                .collect::<Vec<_>>();
            let texts = operands
                .iter()
                .map(|v| v.source().to_string())
                .collect::<Vec<_>>();
            let source = Self::math_source(op, &texts);
            return EirBound::new(
                source,
                self.math_expr(op, operands.into_iter().map(|e| e.expr().clone()).collect()),
            );
        }
        EirBound::new(
            self.array_len_key(owner, len),
            self.array_len_expr(owner, len),
        )
    }
    pub(super) fn array_len_key(&self, owner: Option<DefId>, len: &MirConstExpr) -> String {
        self.array_len_expr(owner, len).fact_key()
    }

    pub(super) fn array_len_expr(&self, owner: Option<DefId>, len: &MirConstExpr) -> EirExpr {
        self.const_expr_value(owner, len)
    }

    fn path_width(&self, owner: Option<DefId>, ty: &MirTypeRef, path: &[String]) -> String {
        match path.last().map(String::as_str) {
            Some("Bit" | "bool" | "Clock" | "Reset") => "1".to_string(),
            Some("nat") => "32".to_string(),
            Some(name) => {
                if let Some(enm) = self.enum_for_type(owner, ty) {
                    self.enum_width(owner, enm)
                } else if self.bundle_for_type(owner, ty).is_some() {
                    self.bundle_width(owner, ty)
                } else {
                    format!("{name}_WIDTH")
                }
            }
            None => "1".to_string(),
        }
    }

    fn path_width_expr(&self, owner: Option<DefId>, ty: &MirTypeRef, path: &[String]) -> EirExpr {
        match path.last().map(String::as_str) {
            Some("Bit" | "bool" | "Clock" | "Reset") => EirExpr::Int(1),
            Some("nat") => EirExpr::Int(32),
            Some(name) => {
                if let Some(enm) = self.enum_for_type(owner, ty) {
                    self.enum_width_expr(owner, enm)
                } else if self.bundle_for_type(owner, ty).is_some() {
                    self.bundle_width_expr(owner, ty)
                } else {
                    EirExpr::ident(format!("{name}_WIDTH"))
                }
            }
            None => EirExpr::Int(1),
        }
    }

    fn generic_width(&self, owner: Option<DefId>, ty: &MirTypeRef) -> String {
        let is_int = matches!(ty.type_name(), Some("UInt" | "Bits" | "SInt"));
        if is_int {
            return ty
                .args()
                .and_then(|args| args.first())
                .map(|arg| self.type_value(owner, arg))
                .unwrap_or_else(|| "1".to_string());
        }
        self.bundle_width(owner, ty)
    }

    fn generic_width_expr(&self, owner: Option<DefId>, ty: &MirTypeRef) -> EirExpr {
        let is_int = matches!(ty.type_name(), Some("UInt" | "Bits" | "SInt"));
        if is_int {
            return ty
                .args()
                .and_then(|args| args.first())
                .map(|arg| self.type_value_expr(owner, arg))
                .unwrap_or(EirExpr::Int(1));
        }
        self.bundle_width_expr(owner, ty)
    }

    fn const_expr_value(&self, owner: Option<DefId>, expr: &MirConstExpr) -> EirExpr {
        if let Some(value) = expr.nat_value() {
            return EirExpr::Int(value);
        }
        if let Some(value) = expr.bool_value() {
            return EirExpr::Bool(value);
        }
        if let Some(name) = expr.ident() {
            return self.type_value_expr(
                owner,
                &MirTypeRef::path_type(vec![name.into()], expr.span()),
            );
        }
        EirExpr::ident(expr.fact_key())
    }

    pub(super) fn type_def_id(&self, owner: Option<DefId>, ty: &MirTypeRef) -> Option<DefId> {
        ElabTypeDefinitionResolver::new(self.program).def_id(owner?, ty)
    }

    pub(super) fn enum_for_type(
        &self,
        owner: Option<DefId>,
        ty: &MirTypeRef,
    ) -> Option<&ElabEnumItem> {
        ElabTypeDefinitionResolver::new(self.program).enum_item(owner, ty)
    }

    pub(super) fn bundle_for_type(
        &self,
        owner: Option<DefId>,
        ty: &MirTypeRef,
    ) -> Option<&ElabBundleItem> {
        ElabTypeDefinitionResolver::new(self.program).bundle(owner, ty)
    }

    pub(super) fn interface_for_type(
        &self,
        owner: Option<DefId>,
        ty: &MirTypeRef,
    ) -> Option<&ElabInterfaceItem> {
        ElabTypeDefinitionResolver::new(self.program).interface(owner, ty)
    }

    pub(super) fn enum_width(&self, owner: Option<DefId>, item: &ElabEnumItem) -> String {
        item.width
            .as_ref()
            .map(|width| self.type_value(owner, width))
            .unwrap_or_else(|| self.enum_value_width(item.max_value).to_string())
    }

    pub(super) fn enum_width_expr(&self, owner: Option<DefId>, item: &ElabEnumItem) -> EirExpr {
        item.width
            .as_ref()
            .map(|width| {
                let value = self.type_value(owner, width);
                value
                    .parse::<u64>()
                    .map(EirExpr::Int)
                    .unwrap_or_else(|_| self.type_value_expr(owner, width))
            })
            .unwrap_or_else(|| {
                EirExpr::Int(
                    self.enum_value_width(item.max_value)
                        .try_into()
                        .unwrap_or(u64::MAX),
                )
            })
    }

    // A declaration still needs unqualified formal parameters for substitution.
    pub(super) fn canonicalize_declared_type(&self, owner: DefId, ty: &MirTypeRef) -> MirTypeRef {
        self.canonicalize_type_for_owner(owner, ty, false)
    }

    fn canonicalize_type_for_owner(&self, owner: DefId, ty: &MirTypeRef, bind: bool) -> MirTypeRef {
        if let Some(path) = ty.path() {
            return self.canonicalize_path_type(owner, ty, path, bind);
        }
        if let Some((len, elem)) = ty.array() {
            return MirTypeRef::array_type(
                len.clone(),
                self.canonicalize_type_for_owner(owner, elem, bind),
                ty.span(),
            );
        }
        if let Some((base, view)) = ty.view_select() {
            return MirTypeRef::view_select_type(
                self.canonicalize_type_for_owner(owner, base, bind),
                view.to_string(),
                ty.span(),
            );
        }
        if let Some(base) = ty.generic_base() {
            let args = ty
                .args()
                .unwrap_or_default()
                .iter()
                .map(|arg| self.canonicalize_type_for_owner(owner, arg, bind))
                .collect();
            return MirTypeRef::generic_type(
                self.canonicalize_type_for_owner(owner, base, bind),
                args,
                ty.span(),
            );
        }
        ty.clone()
    }

    fn canonicalize_path_type(
        &self,
        owner: DefId,
        ty: &MirTypeRef,
        path: &[String],
        bind: bool,
    ) -> MirTypeRef {
        // An open type argument can cross another cell's lexical scope
        // through inplace. Keep its owner so it stays a width parameter even
        // if that cell sees a definition with the same unqualified name.
        if bind
            && let [name] = path
            && self.program.callable_by_def(owner).is_some_and(|cell| {
                cell.generics()
                    .iter()
                    .any(|g| g.kind.is_none() && g.name == *name)
            })
            && let Some(parent) = self.program.canonical_path(owner)
        {
            let mut qualified = parent.segments().to_vec();
            qualified.push(name.clone());
            return MirTypeRef::path_type(qualified, ty.span());
        }
        let def = ElabTypeDefinitionResolver::new(self.program).path_def_id(owner, path);
        let Some(def) = def else {
            return ty.clone();
        };
        if !matches!(
            self.program.def_kind(def),
            Some(
                ElabDefKind::Enum
                    | ElabDefKind::Bundle
                    | ElabDefKind::Interface
                    | ElabDefKind::Const
            )
        ) {
            return ty.clone();
        }
        let Some(canonical_path) = self.program.canonical_path(def) else {
            return ty.clone();
        };
        MirTypeRef::path_type(canonical_path.segments().to_vec(), ty.span())
    }

    fn enum_value_width(&self, value: u64) -> usize {
        if value == 0 {
            1
        } else {
            let bits = u64::from(u64::BITS) - u64::from(value.leading_zeros());
            usize::try_from(bits).unwrap_or(usize::MAX)
        }
    }
}

#[non_exhaustive]
struct ElabTypeDefinitionResolver<'a> {
    program: &'a ElabProgram,
}

impl<'a> ElabTypeDefinitionResolver<'a> {
    fn new(program: &'a ElabProgram) -> Self {
        Self { program }
    }

    fn enum_item(&self, owner: Option<DefId>, ty: &MirTypeRef) -> Option<&'a ElabEnumItem> {
        let def = self.def_id(owner?, ty)?;
        self.program.enum_by_def(def)
    }

    fn bundle(&self, owner: Option<DefId>, ty: &MirTypeRef) -> Option<&'a ElabBundleItem> {
        let def = self.def_id(owner?, ty)?;
        self.program.bundle_by_def(def)
    }

    fn interface(&self, owner: Option<DefId>, ty: &MirTypeRef) -> Option<&'a ElabInterfaceItem> {
        let def = self.def_id(owner?, ty)?;
        self.program.interface_by_def(def)
    }

    fn def_id(&self, owner: DefId, ty: &MirTypeRef) -> Option<DefId> {
        self.def_id_structural(owner, ty)
    }

    fn def_id_structural(&self, owner: DefId, ty: &MirTypeRef) -> Option<DefId> {
        if let Some(path) = ty.path() {
            return self.path_def_id(owner, path);
        }
        if let Some((base, _)) = ty.view_select() {
            return self.def_id_structural(owner, base);
        }
        if let Some(base) = ty.generic_base() {
            return self.def_id_structural(owner, base);
        }
        if let Some((_, elem)) = ty.array() {
            return self.def_id_structural(owner, elem);
        }
        None
    }

    fn generics(&self, owner: DefId) -> &[ElabSignatureGenericParam] {
        if let Some(cell) = self.program.callable_by_def(owner) {
            cell.generics()
        } else if let Some(bundle) = self.program.bundle_by_def(owner) {
            &bundle.generics
        } else if let Some(interface) = self.program.interface_by_def(owner) {
            &interface.generics
        } else {
            &[]
        }
    }

    fn path_def_id(&self, owner: DefId, path: &[String]) -> Option<DefId> {
        if path.len() == 1 {
            // Keep the same lexical precedence as TIR. A type parameter T
            // hides any visible bundle or enum with the same name.
            if self.generics(owner).iter().any(|g| g.name == path[0]) {
                return None;
            }
            return self.program.resolve_def_id(owner, &path[0]);
        }
        self.program.canonical_def_id(path)
    }
}
