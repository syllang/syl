use super::{
    BindingRef, TirConstTerm, TirConstTermResolver, TirGenericArg, TirType, TypePhaseChecker,
    const_term::TirConstResolution,
};
use crate::tir::consts::TirConstKind;
use crate::{CompileError, TirError};
use syl_hir::{DefId, HirLocalKind, HirSignatureGenericParam, LocalId, MirTypeRef};

impl TypePhaseChecker {
    pub(in crate::tir) fn mir_type_kind(&self, ty: &MirTypeRef) -> Option<TirConstKind> {
        let mut current = ty;
        loop {
            if let Some(name) = current.path_name() {
                return match name {
                    "nat" => Some(TirConstKind::Nat),
                    "bool" => Some(TirConstKind::Bool),
                    _ => None,
                };
            }
            if let Some(base) = current.generic_base() {
                current = base;
                continue;
            }
            if let Some((base, _)) = current.view_select() {
                current = base;
                continue;
            }
            if let Some((_, elem)) = current.array() {
                current = elem;
                continue;
            }
            return None;
        }
    }

    pub(super) fn owner_generic_id(&self, owner: DefId, name: &str) -> Option<LocalId> {
        self.hir
            .locals()
            .iter()
            .find(|local| {
                local.owner == owner
                    && local.name == name
                    && matches!(local.kind, HirLocalKind::Generic)
            })
            .map(|local| local.id)
    }

    pub(super) fn check_type_arity(
        &self,
        ty: &TirType,
        n: usize,
        span: syl_span::Span,
    ) -> Result<(), CompileError> {
        if let Some(def) = ty.definition() {
            let formals = self.signature_generics(def);
            if n > formals.len() || formals[n..].iter().any(|g| g.default.is_none()) {
                return Err(CompileError::lowering_at(
                    TirError::TypeMismatch {
                        expected: format!("{} generic arguments for {}", formals.len(), ty.label()),
                        actual: n.to_string(),
                    },
                    span,
                ));
            }
        }
        Ok(())
    }

    pub(in crate::tir) fn check_array_length(
        &self,
        owner: DefId,
        len: &syl_hir::MirConstExpr,
    ) -> Result<(), CompileError> {
        if len.builtin().is_some() {
            return self.check_length(owner, len);
        }
        if let Some(name) = len.ident() {
            return self.check_kind(
                owner,
                &MirTypeRef::path_type(vec![name.into()], len.span()),
                "nat",
            );
        }
        if len.nat_value().is_some() {
            return Ok(());
        }
        if let Some((_, left, right)) = len.binary() {
            self.check_array_length(owner, left)?;
            return self.check_array_length(owner, right);
        }
        Err(CompileError::lowering_at(
            TirError::TypeMismatch {
                expected: "array length of kind nat".into(),
                actual: "non-nat".into(),
            },
            len.span(),
        ))
    }

    // Use signatures even for a forward reference whose body has not been visited.
    pub(in crate::tir) fn generic_kind(&self, owner: DefId, name: &str) -> Option<&str> {
        self.signature_generics(owner)
            .iter()
            .find(|g| g.name == name)
            .map(|g| {
                g.kind
                    .as_ref()
                    .and_then(MirTypeRef::path_name)
                    .unwrap_or("type")
            })
    }

    pub(in crate::tir) fn checked_generic_arg(
        &self,
        owner: DefId,
        formal: &HirSignatureGenericParam,
        arg: &MirTypeRef,
    ) -> Result<TirGenericArg, CompileError> {
        let expected = formal
            .kind
            .as_ref()
            .and_then(MirTypeRef::path_name)
            .unwrap_or("type");
        Self::check_dimension_expansion(arg)?;
        self.check_kind(owner, arg, expected)?;
        if matches!(expected, "nat" | "bool" | "string" | "Str") {
            Ok(TirGenericArg::Const(
                TirConstTermResolver::new(self, owner).resolve_mir_type_ref(arg),
            ))
        } else {
            self.type_from_mir_type_ref(owner, arg)
                .map(Box::new)
                .map(TirGenericArg::Type)
        }
    }

    pub(in crate::tir) fn check_kind(
        &self,
        owner: DefId,
        arg: &MirTypeRef,
        expected: &str,
    ) -> Result<(), CompileError> {
        let name = arg.path_name();
        let actual = if arg
            .type_name()
            .is_some_and(|n| n == "bits_of" || syl_hir::math::NatBuiltin::resolve(n).is_some())
            && arg.args().is_some()
        {
            if arg.type_name() != Some("bits_of") {
                for a in arg.args().unwrap_or_default() {
                    self.check_kind(owner, a, "nat")?;
                }
            }
            "nat"
        } else if let Some(kind) = name.and_then(|n| self.generic_kind(owner, n)) {
            kind
        } else if let Some(name) = name {
            let term = TirConstTermResolver::new(self, owner).resolve_mir_type_ref(arg);
            let value = match term {
                TirConstTerm::NatLiteral(_)
                | TirConstTerm::Binary { .. }
                | TirConstTerm::Builtin { .. } => Some(TirType::Nat),
                TirConstTerm::BoolLiteral(_) => Some(TirType::Bool),
                TirConstTerm::Named {
                    resolution: Some(TirConstResolution::Def(def)),
                    ..
                } if self.hir.consts().contains_key(&def) => {
                    self.declared_def_type(def, &mut Default::default())
                }
                TirConstTerm::Named {
                    resolution: Some(TirConstResolution::Local(id)),
                    ..
                } if self.hir.local(id).is_some_and(|l| {
                    matches!(
                        l.kind,
                        HirLocalKind::Generic
                            | HirLocalKind::Const
                            | HirLocalKind::Loop
                            | HirLocalKind::Var
                    )
                }) =>
                {
                    self.binding_types
                        .get(&BindingRef::Local(id))
                        .and_then(|id| self.type_table.get(*id))
                        .cloned()
                }
                _ => None,
            };
            match value {
                Some(TirType::Nat) => "nat",
                Some(TirType::Bool) => "bool",
                Some(TirType::Str) => "string",
                _ if name == "Domain" => "Domain",
                _ if matches!(name, "nat" | "bool" | "string") => "kind",
                _ => "type",
            }
        } else {
            "type"
        };
        let expected = if expected == "Str" {
            "string"
        } else {
            expected
        };
        if actual != expected {
            return Err(CompileError::lowering_at(
                TirError::TypeMismatch {
                    expected: format!("generic argument of kind {expected}"),
                    actual: format!("{} ({actual})", arg.type_name().unwrap_or("type")),
                },
                arg.span(),
            ));
        }
        Ok(())
    }
}
