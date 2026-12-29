//! Hardware intrinsics share one signature check with expression inference.
use super::{
    TirConstTerm as Term, TirType as T, TypePhaseChecker, consts::TirConstEnv,
    type_system::TirConstTermResolver,
};
use crate::{CompileError, TirError, hir::view::HirDesignViewExt};
use syl_hir::{
    DefId, HirBodyExpr, HirCallArg, HirDefKind, HirExprNode as E, MirBinaryOp, MirTypeRef,
    math::{NatBuiltin, is_bit_builtin},
};

impl TypePhaseChecker {
    pub(super) fn comparison_type(
        &self,
        owner: DefId,
        expr: &HirBodyExpr,
        operands: [&HirBodyExpr; 2],
    ) -> T {
        use super::Phase;
        let hardware = match self.expr_phases.get(&expr.id()) {
            Some(Phase::Hardware | Phase::Comb) => true,
            Some(Phase::Const) => false,
            // Nested operands may be inferred before the body walk has recorded phases.
            None => {
                matches!(
                    self.hir.def_kind(owner),
                    Some(HirDefKind::Cell | HirDefKind::Map)
                ) && operands
                    .into_iter()
                    .any(|e| !matches!(self.infer_expr_type(owner, e), T::Nat | T::Bool))
            }
        };
        if hardware { T::Bit } else { T::Bool }
    }

    pub(super) fn nat_value(&self, owner: DefId, e: &HirBodyExpr) -> Option<u64> {
        TirConstEnv::from_generics(owner, &[], self).const_nat_value(e, self)
    }
    pub(super) fn term_value(&self, t: &Term) -> Option<u64> {
        if let Term::NatLiteral(v) = self.evaluated_const_term(t) {
            Some(v)
        } else {
            t.default_nat(self)
        }
    }
    pub(super) fn type_nat(&self, owner: DefId, ty: &MirTypeRef) -> Option<u64> {
        let r = TirConstTermResolver::new(self, owner);
        if ty.path().is_some() {
            return self.term_value(&r.resolve_mir_type_ref(ty));
        }
        let args = ty.args()?;
        if ty.type_name() == Some("bits_of") && args.len() == 1 {
            return self.packed_width(&self.type_from_mir_type_ref(owner, &args[0]).ok()?);
        }
        let op = NatBuiltin::resolve(ty.type_name()?)?;
        op.evaluate(
            &args
                .iter()
                .map(|a| self.type_nat(owner, a))
                .collect::<Option<Vec<_>>>()?,
        )
    }
    pub(super) fn check_length(
        &self,
        owner: DefId,
        len: &syl_hir::MirConstExpr,
    ) -> Result<(), CompileError> {
        if let Some((name, args)) = len.builtin() {
            let op = NatBuiltin::resolve(name);
            let eval = |e: &syl_hir::MirConstExpr| {
                e.eval_nat(&|name| {
                    self.type_nat(
                        owner,
                        &MirTypeRef::path_type(vec![name.to_owned()], e.span()),
                    )
                })
            };
            if op.is_none_or(|o| o == NatBuiltin::IsPow2 || o.arity() != args.len())
                || op == Some(NatBuiltin::Pow2) && eval(&args[0]).is_some_and(|n| n >= 64)
                || args.iter().any(|a| a.bool_value().is_some())
            {
                return Err(CompileError::lowering_at(
                    TirError::TypeMismatch {
                        expected: "natural array dimension".into(),
                        actual: name.into(),
                    },
                    len.span(),
                ));
            }
            for a in args {
                self.check_array_length(owner, a)?;
            }
        }
        Ok(())
    }
    fn valid_nat_arg(&self, owner: DefId, ty: &MirTypeRef) -> bool {
        let Some(args) = ty.args() else {
            return ty.path().is_some() && !matches!(ty.path_name(), Some("true" | "false"));
        };
        if ty.type_name() == Some("bits_of") {
            return args.len() == 1
                && self
                    .type_from_mir_type_ref(owner, &args[0])
                    .ok()
                    .and_then(|t| self.packed_term(&t))
                    .is_some();
        }
        let Some(op) = ty.type_name().and_then(NatBuiltin::resolve) else {
            return false;
        };
        op != NatBuiltin::IsPow2
            && args.len() == op.arity()
            && args.iter().all(|a| self.valid_nat_arg(owner, a))
            && !(op == NatBuiltin::Pow2 && self.type_nat(owner, &args[0]).is_some_and(|n| n >= 64))
    }
    pub(super) fn width_term(&self, owner: DefId, ty: &MirTypeRef) -> Result<Term, CompileError> {
        Self::check_dimension_expansion(ty)?;
        let term = TirConstTermResolver::new(self, owner).resolve_mir_type_ref(ty);
        if !self.valid_nat_arg(owner, ty)
            || self
                .term_value(&term)
                .is_some_and(|n| n == 0 || n > u64::from(u32::MAX))
        {
            return Err(CompileError::lowering_at(
                TirError::TypeMismatch {
                    expected: "positive natural bit width".into(),
                    actual: term.label(),
                },
                ty.span(),
            ));
        }
        Ok(term)
    }
    pub(super) fn packed_term(&self, t: &T) -> Option<Term> {
        let width = self.width_inner(t, &mut Vec::new())?;
        (!width.invalid_dimension()).then_some(width)
    }

    pub(super) fn packed_width(&self, t: &T) -> Option<u64> {
        self.term_value(&self.packed_term(t)?)
    }

    // Keep each operand's identity until the enclosing type has been
    // specialized. A default width cannot stand in for a caller parameter.
    fn width_inner(&self, t: &T, stack: &mut Vec<DefId>) -> Option<Term> {
        match t {
            T::Bit => Some(Term::NatLiteral(1)),
            T::UInt { width } | T::SInt { width } | T::Bits { width }
                if width.local().is_some()
                    || matches!(
                        width,
                        Term::Expr { .. } | Term::Builtin { .. } | Term::Binary { .. }
                    )
                    || self.term_value(width).is_some() =>
            {
                Some(width.clone())
            }
            T::Array { len, elem } => Some(Term::binary(
                MirBinaryOp::Mul,
                len.clone(),
                self.width_inner(elem, stack)?,
            )),
            T::Named {
                kind: Some(HirDefKind::Enum),
                def: Some(d),
                ..
            } => {
                let item = self.hir.enums().get(d)?;
                if let Some(w) = &item.width {
                    return super::enum_layout::enum_width_value(self, *d, w, &item.name)
                        .ok()
                        .map(Term::NatLiteral);
                }
                let max = super::enum_layout::resolve_enum_values(self, *d, item)
                    .ok()?
                    .into_values()
                    .max()?;
                Some(Term::NatLiteral(u64::from(
                    (64 - max.leading_zeros()).max(1),
                )))
            }
            T::Named {
                kind: Some(HirDefKind::Bundle),
                def: Some(d),
                ..
            } if !stack.contains(d) => {
                stack.push(*d);
                let sum = self.hir.bundles().get(d)?.fields.iter().try_fold(
                    Term::NatLiteral(0),
                    |n, f| {
                        let field = self.field_type_for(t, &f.name)?;
                        Some(Term::binary(
                            MirBinaryOp::Add,
                            n,
                            self.width_inner(&field, stack)?,
                        ))
                    },
                );
                stack.pop();
                sum
            }
            _ => None,
        }
    }
    pub(super) fn bit_call(
        &self,
        owner: DefId,
        callee: &HirBodyExpr,
        args: &[HirCallArg],
    ) -> Option<Result<T, CompileError>> {
        let name = self.expr_name(callee)?;
        if !is_bit_builtin(&name) && NatBuiltin::resolve(&name).is_none() {
            return None;
        }
        let (root, types) = match &callee.node {
            E::GenericApp { callee, args } => (callee.as_ref(), args.as_slice()),
            _ => (callee, &[][..]),
        };
        if self
            .hir
            .expr_resolution(owner, root)
            .ok()
            .flatten()
            .is_some()
        {
            return None;
        }
        let err = |s: &str| {
            CompileError::lowering_at(
                TirError::TypeMismatch {
                    expected: s.into(),
                    actual: format!("call to {name}"),
                },
                callee.span(),
            )
        };
        Some((|| {
            let op = name.as_str();
            let generic = usize::from(matches!(
                op,
                "UInt"
                    | "SInt"
                    | "Bits"
                    | "zext"
                    | "sext"
                    | "resize"
                    | "truncate"
                    | "unpack"
                    | "bits_of"
            ));
            let n = match op {
                "bits_of" => 0,
                "$part_select" => 3,
                "mem_read_comb" => 2,
                _ => NatBuiltin::resolve(op).map_or(1, |m| m.arity()),
            };
            if types.len() != generic || args.len() != n || args.iter().any(|a| a.name.is_some()) {
                return Err(err(&format!(
                    "{generic} generic and {n} positional arguments"
                )));
            }
            if let Some(math) = NatBuiltin::resolve(op) {
                if args
                    .iter()
                    .any(|a| !matches!(self.infer_expr_type(owner, &a.value), T::Nat))
                {
                    return Err(err("natural number arguments"));
                }
                if math == NatBuiltin::Pow2
                    && self
                        .nat_value(owner, &args[0].value)
                        .is_some_and(|n| n >= 64)
                {
                    return Err(err("pow2 exponent below 64"));
                }
                return Ok(if math == NatBuiltin::IsPow2 {
                    T::Bool
                } else {
                    T::Nat
                });
            }
            if op == "bits_of" {
                let t = self.type_from_mir_type_ref(owner, &types[0])?;
                if self.packed_term(&t).is_none() {
                    return Err(err("a packable hardware type"));
                }
                return Ok(T::Nat);
            }
            let actual = self.infer_expr_type(owner, &args[0].value);
            if op == "mem_read_comb" {
                if !self.is_memory_reference(&args[0].value) {
                    return Err(err("memory as first argument"));
                }
                if let T::Array { len, elem } = actual {
                    self.check_address(owner, &len, &args[1].value)?;
                    return Ok(*elem);
                }
                return Err(err("memory array"));
            }
            let width = self.packed_width(&actual);
            if op == "pack" {
                return Ok(T::Bits {
                    width: self
                        .packed_term(&actual)
                        .ok_or_else(|| err("packable hardware value"))?,
                });
            }
            if op == "unpack" {
                let t = self.type_from_mir_type_ref(owner, &types[0])?;
                if !matches!(actual, T::Bits { .. })
                    || !(self.packed_term(&actual) == self.packed_term(&t)
                        || width.is_some() && width == self.packed_width(&t))
                {
                    return Err(err(
                        "Bits with the exact packed width of the destination type",
                    ));
                }
                return Ok(t);
            }
            let input = match &actual {
                T::UInt { width } | T::Bits { width } | T::SInt { width } => width.clone(),
                T::Bit => Term::NatLiteral(1),
                T::Nat if matches!(op, "UInt" | "Bits" | "SInt") => Term::Unknown,
                _ => return Err(err("a bit vector")),
            };
            if op == "$part_select" {
                let w = self
                    .nat_value(owner, &args[2].value)
                    .filter(|w| *w > 0 && *w <= u64::from(u32::MAX))
                    .ok_or_else(|| err("a positive constant part-select width"))?;
                if !matches!(
                    self.infer_expr_type(owner, &args[1].value),
                    T::UInt { .. } | T::Bits { .. } | T::Nat
                ) || width.is_some_and(|n| {
                    w > n
                        || self
                            .constant_index(owner, &args[1].value)
                            .is_some_and(|i| i > n - w)
                }) {
                    return Err(err("an unsigned base and an in-bounds part-select"));
                }
                return Ok(T::UInt {
                    width: Term::NatLiteral(w),
                });
            }
            let out = if let Some(ty) = types.first() {
                let term = self.width_term(owner, ty)?;
                let size = self.term_value(&term);
                if matches!(
                    term,
                    Term::Named {
                        resolution: None,
                        ..
                    } | Term::BoolLiteral(_)
                        | Term::Unknown
                ) {
                    return Err(err("a positive constant destination width"));
                }
                if let Some((a, b)) = width.zip(size)
                    && (matches!(op, "sext" | "zext") && a > b || op == "truncate" && a < b)
                {
                    return Err(err(
                        "extension to a wider or equal width, or truncation to a narrower or equal width",
                    ));
                }
                term
            } else {
                input
            };
            Ok(match op {
                "as_uint" | "UInt" => T::UInt { width: out },
                "as_sint" | "SInt" => T::SInt { width: out },
                "as_bits" | "Bits" => T::Bits { width: out },
                _ => match actual {
                    T::SInt { .. } => T::SInt { width: out },
                    T::UInt { .. } => T::UInt { width: out },
                    _ => T::Bits { width: out },
                },
            })
        })())
    }
    fn constant_index(&self, owner: DefId, expr: &HirBodyExpr) -> Option<u64> {
        match &expr.node {
            E::Int(n) => Some(u64::try_from(*n).unwrap_or(u64::MAX)),
            E::Group(inner) => self.constant_index(owner, inner),
            _ => self.nat_value(owner, expr),
        }
    }
    pub(super) fn check_address(
        &self,
        owner: DefId,
        len: &Term,
        addr: &HirBodyExpr,
    ) -> Result<(), CompileError> {
        if !matches!(
            self.infer_expr_type(owner, addr),
            T::Nat | T::UInt { .. } | T::Bits { .. }
        ) || self
            .term_value(len)
            .zip(self.constant_index(owner, addr))
            .is_some_and(|(n, i)| i >= n)
        {
            return Err(CompileError::lowering_at(
                TirError::TypeMismatch {
                    expected: format!("unsigned memory address below {len}"),
                    actual: self.constant_index(owner, addr).map_or_else(
                        || self.infer_expr_type(owner, addr).label(),
                        |i| i.to_string(),
                    ),
                },
                addr.span(),
            ));
        }
        Ok(())
    }
}
