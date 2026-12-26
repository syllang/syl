use super::{
    BindingRef, TirConstTerm, TirConstTermResolver, TirGenericArg, TirType, TypePhaseChecker,
    const_term::TirConstResolution,
};
use crate::{CompileError, TirError};
use syl_hir::{DefId, HirLocalKind, HirSignatureGenericParam, MirTypeRef};

impl TypePhaseChecker {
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

    pub(super) fn check_kind(
        &self,
        owner: DefId,
        arg: &MirTypeRef,
        expected: &str,
    ) -> Result<(), CompileError> {
        let name = arg.path_name();
        let actual = if let Some(kind) = name.and_then(|n| self.generic_kind(owner, n)) {
            kind
        } else if let Some(name) = name {
            let term = TirConstTermResolver::new(self, owner).resolve_mir_type_ref(arg);
            let value = match term {
                TirConstTerm::NatLiteral(_) => Some(TirType::Nat),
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
                        HirLocalKind::Const | HirLocalKind::Loop | HirLocalKind::Var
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
