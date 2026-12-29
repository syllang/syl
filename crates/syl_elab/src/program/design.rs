use crate::{
    source::{HirDefKind, HirLocalKind, HirPortDirection, HirViewDirection},
    tir::TirType,
};
use std::collections::BTreeMap;
use syl_hir::{DefId, ExprId, HirExtensionMethodIndex, HirPath, HirResolution, LocalId};

use super::{
    body::{ElabExpr, ElabExprNode},
    item::{ElabBundleItem, ElabCallable, ElabConstItem, ElabEnumItem, ElabInterfaceItem},
};

#[non_exhaustive]
pub(crate) struct ElabProgram {
    pub(crate) defs: Vec<ElabDef>,
    pub(crate) canonical_paths: BTreeMap<DefId, HirPath>,
    pub(crate) visible_defs: BTreeMap<HirPath, BTreeMap<String, DefId>>,
    pub(crate) canonical_defs: BTreeMap<HirPath, DefId>,
    pub(crate) expr_resolutions_by_id: BTreeMap<(DefId, ExprId), ElabResolution>,
    pub(crate) extension_methods: HirExtensionMethodIndex,
    pub(crate) expr_types: BTreeMap<(DefId, ExprId), TirType>,
    pub(crate) local_types: BTreeMap<LocalId, TirType>,
    pub(crate) map_return_types: BTreeMap<DefId, TirType>,
    pub(crate) local_kinds: BTreeMap<LocalId, ElabLocalKind>,
    pub(crate) consts: BTreeMap<DefId, ElabConstItem>,
    pub(crate) enums: BTreeMap<DefId, ElabEnumItem>,
    pub(crate) enum_variants: BTreeMap<ElabEnumVariantKey, u64>,
    pub(crate) bundles: BTreeMap<DefId, ElabBundleItem>,
    pub(crate) interfaces: BTreeMap<DefId, ElabInterfaceItem>,
    pub(crate) callables: BTreeMap<DefId, ElabCallable>,
}

impl ElabProgram {
    pub(crate) fn callables(&self) -> &BTreeMap<DefId, ElabCallable> {
        &self.callables
    }

    pub(crate) fn callable_by_def(&self, def: DefId) -> Option<&ElabCallable> {
        self.callables.get(&def)
    }

    pub(crate) fn const_by_def(&self, def: DefId) -> Option<&ElabConstItem> {
        self.consts.get(&def)
    }

    pub(crate) fn enum_by_def(&self, def: DefId) -> Option<&ElabEnumItem> {
        self.enums.get(&def)
    }

    pub(crate) fn bundle_by_def(&self, def: DefId) -> Option<&ElabBundleItem> {
        self.bundles.get(&def)
    }

    pub(crate) fn interface_by_def(&self, def: DefId) -> Option<&ElabInterfaceItem> {
        self.interfaces.get(&def)
    }

    pub(crate) fn def_name(&self, id: DefId) -> Option<&str> {
        self.defs.get(id.get()).map(|def| def.name.as_str())
    }

    pub(crate) fn def_kind(&self, id: DefId) -> Option<ElabDefKind> {
        self.defs.get(id.get()).map(|def| def.kind)
    }

    pub(crate) fn canonical_path(&self, id: DefId) -> Option<&HirPath> {
        self.canonical_paths.get(&id)
    }

    pub(crate) fn resolve_def_id(&self, owner: DefId, name: &str) -> Option<DefId> {
        self.visible_defs
            .get(&self.canonical_path(owner)?.parent())?
            .get(name)
            .copied()
    }

    pub(crate) fn canonical_def_id(&self, path: &[String]) -> Option<DefId> {
        self.canonical_defs
            .get(&HirPath::new(path.to_vec()))
            .copied()
    }

    pub(crate) fn expr_resolution(&self, owner: DefId, expr: &ElabExpr) -> Option<ElabResolution> {
        self.expr_resolutions_by_id
            .get(&(owner, expr.id()))
            .copied()
    }

    pub(crate) fn extension_methods_for(&self, receiver: DefId, name: &str) -> &[DefId] {
        self.extension_methods.methods_for(receiver, name)
    }

    pub(crate) fn expr_type(&self, owner: DefId, expr: &ElabExpr) -> Option<&TirType> {
        self.expr_types.get(&(owner, expr.id()))
    }

    pub(crate) fn local_type(&self, local: LocalId) -> Option<&TirType> {
        self.local_types.get(&local)
    }

    pub(crate) fn local_kind(&self, local: LocalId) -> Option<ElabLocalKind> {
        self.local_kinds.get(&local).copied()
    }

    pub(crate) fn enum_variant_value(&self, owner: DefId, path: &[String]) -> Option<u64> {
        let (variant, enum_path) = path.split_last()?;
        let enum_def = if enum_path.is_empty() {
            self.resolve_def_id(owner, variant)
        } else if enum_path.len() == 1 {
            self.resolve_def_id(owner, &enum_path[0])
        } else {
            self.canonical_def_id(enum_path)
        };
        enum_def.and_then(|def| self.variant_value(def, variant))
    }

    pub(crate) fn enum_variant_value_by_name(
        &self,
        owner: Option<DefId>,
        name: &str,
    ) -> Option<u64> {
        let owner = owner?;
        self.resolve_def_id(owner, name)
            .and_then(|def| self.variant_value(def, name))
    }

    pub(crate) fn enum_variant_field_value(
        &self,
        owner: DefId,
        base: &ElabExpr,
        field: &str,
    ) -> Option<u64> {
        let enum_def = self.enum_variant_base_def(owner, base)?;
        self.variant_value(enum_def, field)
    }

    pub(crate) fn enum_variant_value_for_def(&self, enum_def: DefId, name: &str) -> Option<u64> {
        self.variant_value(enum_def, name)
    }

    fn variant_value(&self, enum_def: DefId, name: &str) -> Option<u64> {
        self.enum_variants
            .get(&ElabEnumVariantKey::new(enum_def, name))
            .copied()
    }

    fn enum_variant_base_def(&self, owner: DefId, expr: &ElabExpr) -> Option<DefId> {
        let mut current = expr;
        loop {
            match &current.node {
                ElabExprNode::Group(inner) => current = inner,
                ElabExprNode::Ident(_) => break,
                _ => return None,
            }
        }
        let ElabResolution::Def(def) = self.expr_resolution(owner, current)? else {
            return None;
        };
        (self.def_kind(def) == Some(ElabDefKind::Enum)).then_some(def)
    }
}

#[non_exhaustive]
pub(crate) struct ElabDef {
    pub(crate) name: String,
    pub(crate) kind: ElabDefKind,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[non_exhaustive]
pub(crate) struct ElabEnumVariantKey {
    pub(crate) enum_def: DefId,
    pub(crate) name: String,
}

impl ElabEnumVariantKey {
    pub(crate) fn new(enum_def: DefId, name: impl Into<String>) -> Self {
        Self {
            enum_def,
            name: name.into(),
        }
    }
}

impl From<&crate::source::HirEnumVariantKey> for ElabEnumVariantKey {
    fn from(value: &crate::source::HirEnumVariantKey) -> Self {
        Self::new(value.enum_def, &value.name)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub(crate) enum ElabDefKind {
    Const,
    Fn,
    Enum,
    Bundle,
    Interface,
    Map,
    Cell,
    ExternCell,
    Unsupported,
}

impl From<HirDefKind> for ElabDefKind {
    fn from(value: HirDefKind) -> Self {
        match value {
            HirDefKind::Const => Self::Const,
            HirDefKind::Fn => Self::Fn,
            HirDefKind::Enum => Self::Enum,
            HirDefKind::Bundle => Self::Bundle,
            HirDefKind::Interface => Self::Interface,
            HirDefKind::Map => Self::Map,
            HirDefKind::Cell => Self::Cell,
            HirDefKind::ExternCell => Self::ExternCell,
            _ => Self::Unsupported,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub(crate) enum ElabResolution {
    Def(DefId),
    Local(LocalId),
    Unsupported,
}

impl From<HirResolution> for ElabResolution {
    fn from(value: HirResolution) -> Self {
        match value {
            HirResolution::Def(def) => Self::Def(def),
            HirResolution::Local(local) => Self::Local(local),
            _ => Self::Unsupported,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub(crate) enum ElabLocalKind {
    Generic,
    Param,
    Result,
    Const,
    Let,
    Var,
    Signal,
    Reg,
    Mem,
    Instance,
    Loop,
    Unsupported,
}

impl From<HirLocalKind> for ElabLocalKind {
    fn from(value: HirLocalKind) -> Self {
        match value {
            HirLocalKind::Generic => Self::Generic,
            HirLocalKind::Param => Self::Param,
            HirLocalKind::Result => Self::Result,
            HirLocalKind::Const => Self::Const,
            HirLocalKind::Let => Self::Let,
            HirLocalKind::Var => Self::Var,
            HirLocalKind::Signal => Self::Signal,
            HirLocalKind::Reg => Self::Reg,
            HirLocalKind::Mem => Self::Mem,
            HirLocalKind::Instance => Self::Instance,
            HirLocalKind::Loop => Self::Loop,
            _ => Self::Unsupported,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub(crate) enum ElabPortDirection {
    In,
    InOut,
    Out,
    Unsupported,
}

impl From<HirPortDirection> for ElabPortDirection {
    fn from(value: HirPortDirection) -> Self {
        match value {
            HirPortDirection::In => Self::In,
            HirPortDirection::InOut => Self::InOut,
            HirPortDirection::Out => Self::Out,
            _ => Self::Unsupported,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub(crate) enum ElabViewDirection {
    In,
    InOut,
    Out,
    Unsupported,
}

impl From<HirViewDirection> for ElabViewDirection {
    fn from(value: HirViewDirection) -> Self {
        match value {
            HirViewDirection::In => Self::In,
            HirViewDirection::InOut => Self::InOut,
            HirViewDirection::Out => Self::Out,
            _ => Self::Unsupported,
        }
    }
}
