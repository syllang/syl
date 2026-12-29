use super::const_term::TirConstResolution;
use super::{TirConstTerm, TirGenericArg, TirType, TypePhaseChecker};
use crate::hir::view::HirDesignViewExt;
use crate::tir::{BindingKind, BindingRef, BuiltinIntrinsic, BuiltinResolver, consts::TirConstEnv};
use crate::{CompileError, TirError, hir::HirBodyExpr};
use std::collections::BTreeMap;
use syl_hir::{DefId, LocalId};

pub(in crate::tir) fn is_int_literal(expr: &HirBodyExpr) -> bool {
    match &expr.node {
        crate::hir::HirExprNode::Int(_) => true,
        crate::hir::HirExprNode::Unary {
            op: syl_syntax::UnaryOp::Neg,
            expr,
        } => is_int_literal(expr),
        crate::hir::HirExprNode::Group(inner) => is_int_literal(inner),
        crate::hir::HirExprNode::Match { arms, .. } => {
            !arms.is_empty() && arms.iter().all(|arm| is_int_literal(&arm.value))
        }
        crate::hir::HirExprNode::Select { arms, .. } => {
            !arms.is_empty() && arms.iter().all(|arm| is_int_literal(&arm.value))
        }
        _ => false,
    }
}

impl TypePhaseChecker {
    fn is_contextual_hardware_value(&self, owner: DefId, expr: &HirBodyExpr) -> bool {
        use crate::hir::HirExprNode;
        match &expr.node {
            HirExprNode::Group(inner) => self.is_contextual_hardware_value(owner, inner),
            HirExprNode::Match { arms, .. } => {
                !arms.is_empty()
                    && arms
                        .iter()
                        .all(|arm| self.is_contextual_hardware_value(owner, &arm.value))
            }
            HirExprNode::Select { arms, .. } => {
                !arms.is_empty()
                    && arms
                        .iter()
                        .all(|arm| self.is_contextual_hardware_value(owner, &arm.value))
            }
            HirExprNode::Call { callee, .. } => matches!(
                BuiltinResolver::new(&self.hir, Some(owner)).resolve_call_callee(callee),
                Some(BuiltinIntrinsic::Zero | BuiltinIntrinsic::HighZ)
            ),
            _ => {
                // Software matches share this helper but keep literal-only coercion.
                is_int_literal(expr)
                    || (!self.hir.fns().contains_key(&owner) && self.is_const_nat_expr(owner, expr))
            }
        }
    }

    fn is_const_nat_expr(&self, owner: DefId, expr: &HirBodyExpr) -> bool {
        use crate::hir::{HirExprNode, resolve::HirResolution};
        if !matches!(self.infer_expr_type(owner, expr), TirType::Nat) {
            return false;
        }
        match &expr.node {
            HirExprNode::Int(_) => true,
            HirExprNode::Ident(_) => match self.hir.expr_resolution(owner, expr).ok().flatten() {
                Some(HirResolution::Def(def)) => self.hir.consts().contains_key(&def),
                Some(HirResolution::Local(id)) => matches!(
                    self.binding_kinds.get(&BindingRef::Local(id)),
                    Some(BindingKind::Const | BindingKind::Generic)
                ),
                _ => false,
            },
            HirExprNode::Group(inner) | HirExprNode::Unary { expr: inner, .. } => {
                self.is_const_nat_expr(owner, inner)
            }
            HirExprNode::Binary { left, right, .. } => {
                self.is_const_nat_expr(owner, left) && self.is_const_nat_expr(owner, right)
            }
            _ => TirConstEnv::from_generics(owner, &[], self)
                .const_nat_value(expr, self)
                .is_some(),
        }
    }

    /// A producer may feed a consumer, or a parent may forward its own
    /// view. Every array dimension, interface and payload must still match.
    pub(in crate::tir) fn compatible_view_arguments(
        &self,
        expected: &TirType,
        actual: &TirType,
    ) -> bool {
        use TirType::{Array, View};
        let same_shape = match (expected, actual) {
            (Array { len: a, .. }, Array { len: b, .. }) => self.same_array_length(a, b),
            (View { .. }, View { .. }) => true,
            _ => false,
        };
        same_shape
            && matches!((expected.endpoint_element(), actual.endpoint_element()),
                (View { base: a, .. }, View { base: b, .. })
                if a.definition().is_some() && a.definition() == b.definition()
                    && self.types_compatible_for_return(a, b, false))
    }

    pub(in crate::tir) fn types_compatible_for_return(
        &self,
        expected: &TirType,
        actual: &TirType,
        int_literal: bool,
    ) -> bool {
        use TirType::*;
        if matches!(expected, Unknown) || matches!(actual, Unknown) || expected == actual {
            return true;
        }
        if int_literal && matches!(actual, Nat) {
            return matches!(
                expected,
                Nat | Bit | UInt { .. } | SInt { .. } | Bits { .. }
            );
        }
        match (expected, actual) {
            (UInt { width: a }, UInt { width: b })
            | (Bits { width: a }, Bits { width: b })
            | (SInt { width: a }, SInt { width: b }) => self.const_terms_compatible(a, b),
            (Array { len: a, elem: ae }, Array { len: b, elem: be }) => {
                self.same_array_length(a, b) && self.types_compatible_for_return(ae, be, false)
            }
            (View { base: a, view: av }, View { base: b, view: bv }) => {
                av == bv && self.types_compatible_for_return(a, b, false)
            }
            (
                Named {
                    def: a,
                    generic: ag,
                    args: aa,
                    ..
                },
                Named {
                    def: b,
                    generic: bg,
                    args: ba,
                    ..
                },
            ) => {
                ((a.is_some() && a == b) || (ag.is_some() && ag == bg))
                    && aa.len() == ba.len()
                    && aa.iter().zip(ba).all(|(a, b)| match (a, b) {
                        (TirGenericArg::Type(a), TirGenericArg::Type(b)) => {
                            self.types_compatible_for_return(a, b, false)
                        }
                        (TirGenericArg::Const(a), TirGenericArg::Const(b)) => {
                            self.const_terms_compatible(a, b)
                        }
                        _ => false,
                    })
            }
            _ => false,
        }
    }

    pub(in crate::tir) fn expr_compatible_for_return(
        &self,
        expected: &TirType,
        expr: &HirBodyExpr,
    ) -> bool {
        use crate::hir::HirExprNode;
        match &expr.node {
            HirExprNode::Group(inner) => self.expr_compatible_for_return(expected, inner),
            HirExprNode::Match { arms, .. } => arms
                .iter()
                .all(|arm| self.expr_compatible_for_return(expected, &arm.value)),
            HirExprNode::Select { arms, .. } => arms
                .iter()
                .all(|arm| self.expr_compatible_for_return(expected, &arm.value)),
            _ => self.current_owner().is_ok_and(|owner| {
                self.types_compatible_for_return(
                    expected,
                    &self.infer_expr_type(owner, expr),
                    self.is_contextual_hardware_value(owner, expr),
                )
            }),
        }
    }

    // A complete array length must be positive. On that domain, N-K and
    // max(N,K)-K have the same value. Never strip a clamp inside a larger
    // expression, where an intermediate zero might turn into a positive size.
    fn same_array_length(&self, a: &TirConstTerm, b: &TirConstTerm) -> bool {
        fn difference(term: &TirConstTerm) -> Option<(&TirConstTerm, &TirConstTerm)> {
            use TirConstTerm::{Binary, Builtin};
            let Binary {
                op: syl_hir::MirBinaryOp::Sub,
                left,
                right,
            } = term
            else {
                return None;
            };
            if let Builtin { name, args } = &**left
                && name == "max"
                && let [a, b] = args.as_slice()
            {
                if a == right.as_ref() {
                    return Some((b, right));
                }
                if b == right.as_ref() {
                    return Some((a, right));
                }
            }
            Some((left, right))
        }
        let a = self.evaluated_const_term(a);
        let b = self.evaluated_const_term(b);
        a == b || matches!((difference(&a), difference(&b)), (Some(x), Some(y)) if x == y)
    }

    fn const_terms_compatible(&self, a: &TirConstTerm, b: &TirConstTerm) -> bool {
        let a = self.evaluated_const_term(a);
        let b = self.evaluated_const_term(b);
        a == b
    }

    pub(in crate::tir) fn evaluated_const_term(&self, term: &TirConstTerm) -> TirConstTerm {
        if let TirConstTerm::Named {
            resolution: Some(TirConstResolution::Local(id)),
            ..
        } = term
        {
            if let Some(n) = self.local_nats.get(id) {
                return TirConstTerm::NatLiteral(*n);
            }
            if let Some(b) = self.local_bools.get(id) {
                return TirConstTerm::BoolLiteral(*b);
            }
        }
        if let TirConstTerm::Named {
            resolution: Some(TirConstResolution::Def(def)),
            ..
        } = term
            && let Some(item) = self.hir.consts().get(def)
            && self.active_widths.borrow_mut().insert(*def)
        {
            // A layout queried by bits_of can depend on the constant currently being evaluated.
            let env = TirConstEnv::from_generics(*def, &[], self);
            let value = env.const_nat_value(&item.value, self);
            let boolean = value
                .is_none()
                .then(|| env.const_bool_value(&item.value, self))
                .flatten();
            self.active_widths.borrow_mut().remove(def);
            if let Some(n) = value {
                return TirConstTerm::NatLiteral(n);
            }
            if let Some(b) = boolean {
                return TirConstTerm::BoolLiteral(b);
            }
        }
        term.map_operands(|term| self.evaluated_const_term(term))
    }

    pub(in crate::tir) fn check_branch_types<'a>(
        &self,
        values: impl IntoIterator<Item = &'a HirBodyExpr>,
        errors: &mut Vec<CompileError>,
    ) {
        let Ok(owner) = self.current_owner() else {
            return;
        };
        let values = values
            .into_iter()
            .map(|expr| (expr, self.infer_expr_type(owner, expr)))
            .collect::<Vec<_>>();
        // Constant nats and zero/high-Z intrinsics take their hardware type from a typed arm.
        let expected = values
            .iter()
            .find(|(expr, ty)| {
                !self.is_contextual_hardware_value(owner, expr) && !matches!(ty, TirType::Unknown)
            })
            .or_else(|| {
                values
                    .iter()
                    .find(|(_, ty)| !matches!(ty, TirType::Unknown))
            });
        let Some((_, expected)) = expected else {
            return;
        };
        for (expr, actual) in &values {
            if !self.hir.fns().contains_key(&owner)
                && matches!(
                    expected,
                    TirType::Bit
                        | TirType::Bits { .. }
                        | TirType::UInt { .. }
                        | TirType::SInt { .. }
                )
            {
                Self::record_recoverable(errors, self.check_hardware_type(expected, expr));
            } else if !self.types_compatible_for_return(
                expected,
                actual,
                self.is_contextual_hardware_value(owner, expr),
            ) {
                errors.push(CompileError::lowering_at(
                    TirError::TypeMismatch {
                        expected: expected.label(),
                        actual: actual.label(),
                    },
                    expr.span(),
                ));
            }
        }
    }

    pub(in crate::tir) fn field_type_for(&self, base: &TirType, field: &str) -> Option<TirType> {
        use crate::hir::view::HirDesignViewExt;
        if let TirType::Array { len, elem } = base {
            return Some(TirType::Array {
                len: len.clone(),
                elem: Box::new(self.field_type_for(elem, field)?),
            });
        }
        let def = base.definition()?;
        let field_ty = self
            .hir
            .member_field_type(def, base.selected_view(), field)?;
        let generics = self.signature_generics(def);
        let bindings = generics
            .iter()
            .zip(base.generic_args())
            .filter_map(|(generic, arg)| Some((generic.id?, arg.clone())))
            .collect();
        self.instantiated_type(def, &field_ty, &bindings).ok()
    }

    pub(in crate::tir) fn instantiated_type(
        &self,
        def: DefId,
        declared: &syl_hir::MirTypeRef,
        bindings: &BTreeMap<LocalId, TirGenericArg>,
    ) -> Result<TirType, CompileError> {
        let mut result = self.decoded_type(def, declared)?.substitute(bindings);
        if let TirType::Array { .. } = result {
            // A computed dimension, unlike a bare generic, is not a single
            // local id. Substitute on its original tree before comparing it.
            let actuals = self
                .signature_generics(def)
                .iter()
                .filter_map(|formal| {
                    let TirGenericArg::Const(term) = bindings.get(&formal.id?)? else {
                        return None;
                    };
                    let value = self.evaluated_const_term(term);
                    let ty = syl_hir::MirTypeRef::path_type(vec![value.label()], formal.span);
                    Some((formal.name.clone(), ty))
                })
                .collect();
            let specialized = declared.subst(&actuals);
            let mut source = &specialized;
            let mut output = &mut result;
            while let (Some((dimension, inner)), TirType::Array { len, elem }) =
                (source.array(), output)
            {
                if matches!(len, TirConstTerm::Expr { .. }) {
                    use crate::ir::mir::MirConstExprFacts;
                    *len = dimension
                        .eval_nat(&|_| None)
                        .map(TirConstTerm::NatLiteral)
                        .unwrap_or_else(|| TirConstTerm::Expr {
                            label: dimension.fact_key(),
                        });
                }
                source = inner;
                output = elem;
            }
        }
        self.check_dimensions(&result, declared.span())?;
        Ok(result)
    }
}

impl TirType {
    /// Interface arrays flatten to one vector per field. The direction of
    /// each field follows its element view, while the layout keeps the count.
    pub(crate) fn endpoint_element(&self) -> &Self {
        match self {
            Self::Array { elem, .. } if matches!(elem.as_ref(), Self::View { .. }) => elem,
            _ => self,
        }
    }

    pub(in crate::tir) fn substitute(&self, bindings: &BTreeMap<LocalId, TirGenericArg>) -> Self {
        match self {
            Self::Named {
                generic: Some(id), ..
            } if bindings.contains_key(id) => match &bindings[id] {
                TirGenericArg::Type(ty) => (**ty).clone(),
                _ => self.clone(),
            },
            Self::Named {
                name,
                def,
                generic,
                kind,
                args,
            } => Self::Named {
                name: name.clone(),
                def: *def,
                generic: *generic,
                kind: *kind,
                args: args
                    .iter()
                    .map(|arg| match arg {
                        TirGenericArg::Type(ty) => {
                            TirGenericArg::Type(Box::new(ty.substitute(bindings)))
                        }
                        TirGenericArg::Const(term) => {
                            TirGenericArg::Const(term.substitute(bindings))
                        }
                    })
                    .collect(),
            },
            Self::UInt { width } => Self::UInt {
                width: width.substitute(bindings),
            },
            Self::Bits { width } => Self::Bits {
                width: width.substitute(bindings),
            },
            Self::SInt { width } => Self::SInt {
                width: width.substitute(bindings),
            },
            Self::Array { len, elem } => Self::Array {
                len: len.substitute(bindings),
                elem: Box::new(elem.substitute(bindings)),
            },
            Self::View { base, view } => Self::View {
                base: Box::new(base.substitute(bindings)),
                view: view.clone(),
            },
            Self::Clock { domain } => Self::Clock {
                domain: domain.as_ref().map(|d| Box::new(d.substitute(bindings))),
            },
            Self::Reset {
                domain,
                mode,
                polarity,
            } => Self::Reset {
                mode: *mode,
                polarity: *polarity,
                domain: domain.as_ref().map(|d| Box::new(d.substitute(bindings))),
            },
            _ => self.clone(),
        }
    }
}

impl TirConstTerm {
    // A symbolic default can mention several earlier defaults, each
    // already specialized in the caller. Check their total work before
    // cloning them into this expression. Bound arguments are visited once
    // per occurrence, never substituted again.
    pub(in crate::tir) fn check_expanded_size(
        &self,
        bindings: &BTreeMap<LocalId, TirGenericArg>,
        span: syl_span::Span,
    ) -> Result<(), CompileError> {
        let limit = crate::ir::const_mir::STEP_LIMIT;
        let mut pending = vec![(self, true)];
        for _ in 0..limit {
            let Some((term, unbound)) = pending.pop() else {
                break;
            };
            match term {
                Self::Binary { left, right, .. } => {
                    pending.push((left, unbound));
                    pending.push((right, unbound));
                }
                Self::Builtin { args, .. } => pending.extend(args.iter().map(|a| (a, unbound))),
                _ if unbound => {
                    let Some(TirGenericArg::Const(arg)) =
                        term.local().and_then(|id| bindings.get(&id))
                    else {
                        continue;
                    };
                    pending.push((arg, false));
                }
                _ => {}
            }
        }
        if !pending.is_empty() {
            return Err(CompileError::lowering_at(
                crate::ConstEvalError::StepLimitExceeded { limit },
                span,
            ));
        }
        Ok(())
    }

    pub(in crate::tir) fn substitute(&self, bindings: &BTreeMap<LocalId, TirGenericArg>) -> Self {
        if let Self::Named {
            resolution: Some(TirConstResolution::Local(id)),
            ..
        } = self
            && let Some(TirGenericArg::Const(term)) = bindings.get(id)
        {
            return term.clone();
        }
        self.map_operands(|term| term.substitute(bindings))
    }
}

impl TypePhaseChecker {
    pub(in crate::tir) fn infer_branch_type<'a>(
        &self,
        owner: syl_hir::DefId,
        values: impl Iterator<Item = &'a HirBodyExpr>,
    ) -> TirType {
        let mut literal = TirType::Unknown;
        for expr in values {
            let ty = self.infer_expr_type(owner, expr);
            if !matches!(ty, TirType::Unknown) {
                if !self.is_contextual_hardware_value(owner, expr) {
                    return ty;
                }
                literal = ty;
            }
        }
        literal
    }

    pub(super) fn declared_def_type(
        &self,
        def: syl_hir::DefId,
        visited: &mut std::collections::BTreeSet<syl_hir::DefId>,
    ) -> Option<TirType> {
        if let Some(ty) = self.binding_types.get(&crate::tir::BindingRef::Def(def)) {
            return self.type_table.get(*ty).cloned();
        }
        if !visited.insert(def) {
            return None;
        }
        let result = if let Some(item) = self.hir.fns().get(&def) {
            item.ret_ty
                .as_ref()
                .and_then(|ty| self.type_from_mir_type_ref(def, &ty.ty).ok())
        } else if let Some(item) = self.hir.maps().get(&def) {
            item.ret_ty
                .as_ref()
                .and_then(|ty| self.type_from_mir_type_ref(def, &ty.ty).ok())
        } else if let Some(item) = self.hir.consts().get(&def) {
            if let Some(ty) = &item.ty {
                self.type_from_mir_type_ref(def, ty).ok()
            } else {
                self.const_decl_expr_type(def, &item.value, visited)
            }
        } else {
            None
        };
        visited.remove(&def);
        result
    }
    fn const_decl_expr_type(
        &self,
        owner: syl_hir::DefId,
        expr: &HirBodyExpr,
        visited: &mut std::collections::BTreeSet<syl_hir::DefId>,
    ) -> Option<TirType> {
        use crate::hir::{HirExprNode, resolve::HirResolution};
        match &expr.node {
            HirExprNode::Int(_) => Some(TirType::Nat),
            HirExprNode::Bool(_) => Some(TirType::Bool),
            HirExprNode::Str(_) => Some(TirType::Str),
            HirExprNode::Ident(_) => match self.hir.expr_resolution(owner, expr).ok().flatten()? {
                HirResolution::Def(def) => self.declared_def_type(def, visited),
                _ => None,
            },
            HirExprNode::Group(inner) => self.const_decl_expr_type(owner, inner, visited),
            HirExprNode::Unary {
                op: syl_syntax::UnaryOp::Not,
                ..
            } => Some(TirType::Bool),
            HirExprNode::Unary { .. } => Some(TirType::Nat),
            HirExprNode::Binary { op, .. } => Some(if self.binary_returns_bool(*op) {
                TirType::Bool
            } else {
                TirType::Nat
            }),
            HirExprNode::Aggregate { ty, .. } => self.type_from_mir_type_ref(owner, ty).ok(),
            HirExprNode::Call { callee, .. } => self.const_decl_expr_type(owner, callee, visited),
            HirExprNode::Field { base, field } => {
                self.field_type_for(&self.const_decl_expr_type(owner, base, visited)?, field)
            }
            _ => None,
        }
    }
}
