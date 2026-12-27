use super::TypePhaseChecker;
use crate::{
    hir::HirLocalKind,
    hir::view::HirDesignViewExt,
    ir::mir::{MirConstExpr, MirConstExprFacts, MirTypeRef},
};
use syl_hir::{DefId, LocalId};

#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum TirConstTerm {
    Unknown,
    NatLiteral(u64),
    BoolLiteral(bool),
    // Equality includes semantic resolution so same labels from different locals do not collapse.
    Named {
        name: String,
        resolution: Option<TirConstResolution>,
    },
    Expr {
        label: String,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum TirConstResolution {
    Def(DefId),
    Local(LocalId),
}

impl TirConstTerm {
    pub(crate) fn remap_ids(
        &self,
        def_of: &impl Fn(DefId) -> Option<DefId>,
        local_of: &impl Fn(LocalId) -> Option<LocalId>,
    ) -> Self {
        match self {
            Self::Named { name, resolution } => Self::Named {
                name: name.clone(),
                resolution: resolution.and_then(|resolution| match resolution {
                    TirConstResolution::Def(id) => def_of(id).map(TirConstResolution::Def),
                    TirConstResolution::Local(id) => local_of(id).map(TirConstResolution::Local),
                }),
            },
            other => other.clone(),
        }
    }

    pub(in crate::tir) fn default_nat(&self, checker: &TypePhaseChecker) -> Option<u64> {
        match self {
            Self::Named {
                resolution: Some(TirConstResolution::Local(id)),
                ..
            } => checker.generic_defaults.get(id).copied(),
            _ => None,
        }
    }

    pub fn label(&self) -> String {
        match self {
            Self::Unknown => "<unknown>".to_string(),
            Self::NatLiteral(value) => value.to_string(),
            Self::BoolLiteral(value) => value.to_string(),
            Self::Named { name, .. } => name.clone(),
            Self::Expr { label } => label.clone(),
        }
    }

    pub(in crate::tir) fn local(&self) -> Option<LocalId> {
        match self {
            Self::Named {
                resolution: Some(TirConstResolution::Local(id)),
                ..
            } => Some(*id),
            _ => None,
        }
    }
}

#[non_exhaustive]
pub(crate) struct TirConstTermResolver<'checker> {
    checker: &'checker TypePhaseChecker,
    owner: DefId,
}

impl<'checker> TirConstTermResolver<'checker> {
    pub(crate) fn new(checker: &'checker TypePhaseChecker, owner: DefId) -> Self {
        Self { checker, owner }
    }

    pub(crate) fn resolve_mir_type_ref(&self, ty: &MirTypeRef) -> TirConstTerm {
        if let Some(path) = ty.path() {
            let Some(name) = path.last() else {
                return TirConstTerm::Unknown;
            };
            if let Ok(value) = name.parse::<u64>() {
                return TirConstTerm::NatLiteral(value);
            }
            if let Some(TirConstResolution::Local(id)) = self.resolve_mir_type_path(path, ty) {
                if let Some(term) = self.checker.local_widths.get(&id) {
                    return term.clone();
                }
                if let Some(n) = self.checker.local_nats.get(&id) {
                    return TirConstTerm::NatLiteral(*n);
                }
            }
            return match name.as_str() {
                "true" => TirConstTerm::BoolLiteral(true),
                "false" => TirConstTerm::BoolLiteral(false),
                _ => TirConstTerm::Named {
                    name: name.clone(),
                    resolution: self.resolve_mir_type_path(path, ty),
                },
            };
        }
        if ty.type_name() == Some("bits_of")
            && let Some([arg]) = ty.args()
            && let Ok(t) = self.checker.type_from_mir_type_ref(self.owner, arg)
            && let Some(term) = self.checker.packed_term(&t)
        {
            return term;
        }
        if let Some(n) = self.checker.type_nat(self.owner, ty) {
            return TirConstTerm::NatLiteral(n);
        }
        TirConstTerm::Expr {
            label: self.checker.mir_type_label(self.owner, ty),
        }
    }

    pub(crate) fn resolve_mir_const_expr(&self, expr: &MirConstExpr) -> TirConstTerm {
        if let Some(value) = expr.eval_nat(&|name| {
            let arg = MirTypeRef::path_type(vec![name.into()], expr.span());
            let term = self.resolve_mir_type_ref(&arg);
            if expr.ident().is_some() && !matches!(term, TirConstTerm::NatLiteral(_)) {
                return None;
            }
            // A generic default can prove a bound but cannot replace the
            // formal parameter in the type of an overridable array.
            match self.checker.evaluated_const_term(&term) {
                TirConstTerm::NatLiteral(n) => Some(n),
                _ => None,
            }
        }) {
            return TirConstTerm::NatLiteral(value);
        }
        if let Some(value) = expr.bool_value() {
            return TirConstTerm::BoolLiteral(value);
        }
        if let Some(name) = expr.ident() {
            return TirConstTerm::Named {
                name: name.to_string(),
                resolution: self
                    .resolve_owner_generic_or_param(name, expr.span().start)
                    .or_else(|| {
                        self.checker
                            .hir
                            .resolve_def_id(self.owner, name)
                            .map(TirConstResolution::Def)
                    }),
            };
        }
        TirConstTerm::Expr {
            label: expr.fact_key(),
        }
    }

    fn resolve_mir_type_path(
        &self,
        path: &[String],
        ty: &MirTypeRef,
    ) -> Option<TirConstResolution> {
        match path {
            [name] => self
                .resolve_owner_generic_or_param(name, ty.span().start)
                .or_else(|| {
                    self.checker
                        .hir
                        .resolve_def_id(self.owner, name)
                        .map(TirConstResolution::Def)
                }),
            _ => self
                .checker
                .hir
                .type_def_for_mir_type(self.owner, ty)
                .map(TirConstResolution::Def),
        }
    }

    fn resolve_owner_generic_or_param(&self, name: &str, at: usize) -> Option<TirConstResolution> {
        self.checker
            .hir
            .locals()
            .iter()
            .rev()
            .find(|local| {
                local.owner == self.owner
                    && local.name == name
                    && (local.span.start <= at || matches!(local.kind, HirLocalKind::Generic))
                    && matches!(
                        local.kind,
                        HirLocalKind::Generic
                            | HirLocalKind::Param
                            | HirLocalKind::Const
                            | HirLocalKind::Loop
                            | HirLocalKind::Var
                    )
            })
            .map(|local| TirConstResolution::Local(local.id))
    }
}

impl std::fmt::Display for TirConstTerm {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.label())
    }
}
