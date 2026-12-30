use super::binding::{BindingKind, BindingRef};
use super::phase::Phase;
use super::type_system::{TirType, TirTypeTable, TypeId};
#[cfg(test)]
use crate::hir::HirDefKind;
use crate::hir::HirDesign;
use derive_builder::Builder;
use getset::Getters;
use std::{collections::BTreeMap, sync::Arc};
#[cfg(test)]
use syl_hir::DefId;
use syl_hir::{ExprId, HirEnumVariantKey};

mod words;
pub(crate) use words::ScalarDomain;

/// Typed analysis aggregate over a resolved [`HirDesign`].
///
/// Aggregate root for TIR: owns the HIR snapshot plus type/phase/binding side
/// tables keyed by stable HIR ids. Fields are private; use derived getters
/// (`type_table()`, `expr_types()`, …) and the custom `hir()` projection.
/// Prefer [`TypePhaseChecker`](super::TypePhaseChecker) for construction —
/// there are no public mutators because a finished TIR design is read-only.
///
/// Built by `TypePhaseChecker::finish` via `TirDesignBuilder`, then consumed
/// by facts, elab, query, and IDE layers.
#[derive(Getters, Builder)]
#[getset(get = "pub")]
#[builder(pattern = "owned", build_fn(name = "try_build"), vis = "pub(super)")]
#[non_exhaustive]
pub struct TirDesign {
    /// Underlying HIR; exposed as `&HirDesign` via [`Self::hir`], not as `Arc`.
    #[getset(skip)]
    hir: Arc<HirDesign>,
    // When TIR builds const MIR during checking, carry the active layout
    // dependencies through nested function bodies and bits_of calls.
    #[getset(skip)]
    #[builder(default)]
    active_widths: std::collections::BTreeSet<syl_hir::DefId>,
    type_table: TirTypeTable,
    enum_variant_values: BTreeMap<HirEnumVariantKey, u64>,
    expr_phases: BTreeMap<ExprId, Phase>,
    expr_types: BTreeMap<ExprId, TypeId>,
    binding_kinds: BTreeMap<BindingRef, BindingKind>,
    binding_types: BTreeMap<BindingRef, TypeId>,
}

impl TirDesignBuilder {
    /// Builds a finished TIR design. All fields must be set.
    pub(super) fn build(self) -> TirDesign {
        self.try_build()
            .expect("TirDesignBuilder fields must be complete")
    }
}

/// Side tables copied from per-owner TIR onto one aggregated arena.
pub(crate) struct RemappedTirTables {
    pub(crate) type_table: TirTypeTable,
    pub(crate) enum_variant_values: BTreeMap<HirEnumVariantKey, u64>,
    pub(crate) expr_phases: BTreeMap<ExprId, Phase>,
    pub(crate) expr_types: BTreeMap<ExprId, TypeId>,
    pub(crate) binding_kinds: BTreeMap<BindingRef, BindingKind>,
    pub(crate) binding_types: BTreeMap<BindingRef, TypeId>,
}

impl TirDesign {
    /// Project a field with the receiver's actual generic arguments. Both
    /// the input and returned type belong to this design's HIR arena.
    pub fn project_field(&self, receiver: &TirType, field: &str) -> Option<TirType> {
        super::TypePhaseChecker::new(self.hir.clone()).field_type_for(receiver, field)
    }

    pub(crate) fn constant_nat(
        &self,
        owner: syl_hir::DefId,
        expr: &syl_hir::HirBodyExpr,
    ) -> Option<u64> {
        super::TypePhaseChecker::new(self.hir.clone()).nat_value(owner, expr)
    }

    pub(crate) fn width_resolver(&self) -> PackedWidthResolver {
        PackedWidthResolver(
            self.hir.clone(),
            self.active_widths.clone(),
            words::WordTypes::new(self),
        )
    }

    /// Assembles a design from an aggregated HIR arena and remapped side tables.
    pub(crate) fn from_remapped(hir: Arc<HirDesign>, tables: RemappedTirTables) -> Self {
        TirDesignBuilder::default()
            .hir(hir)
            .type_table(tables.type_table)
            .enum_variant_values(tables.enum_variant_values)
            .expr_phases(tables.expr_phases)
            .expr_types(tables.expr_types)
            .binding_kinds(tables.binding_kinds)
            .binding_types(tables.binding_types)
            .build()
    }

    /// Returns the underlying resolved HIR design.
    pub fn hir(&self) -> &HirDesign {
        &self.hir
    }

    pub fn debug_dump(&self) -> String {
        format!(
            "tir hir_defs={} hir_locals={} enum_values={} expr_phases={} expr_types={} bindings={} binding_types={}",
            self.hir.defs().len(),
            self.hir.locals().len(),
            self.enum_variant_values.len(),
            self.expr_phases.len(),
            self.expr_types.len(),
            self.binding_kinds.len(),
            self.binding_types.len(),
        )
    }

    pub fn type_count(&self) -> usize {
        self.expr_types.len() + self.binding_types.len()
    }

    #[cfg(test)]
    pub fn binding_type_definition(&self, binding: BindingRef) -> Option<DefId> {
        self.binding_types
            .get(&binding)
            .and_then(|ty| self.type_table.get(*ty))
            .and_then(TirType::definition)
    }

    #[cfg(test)]
    pub fn binding_type_definition_kind(&self, binding: BindingRef) -> Option<HirDefKind> {
        self.binding_types
            .get(&binding)
            .and_then(|ty| self.type_table.get(*ty))
            .and_then(TirType::definition_kind)
    }

    #[cfg(test)]
    pub fn binding_type_label(&self, binding: BindingRef) -> Option<String> {
        self.binding_types
            .get(&binding)
            .and_then(|ty| self.type_table.get(*ty))
            .map(TirType::label)
    }

    pub fn known_type_label(&self, id: ExprId) -> Option<String> {
        self.expr_types
            .get(&id)
            .and_then(|ty| self.type_table.get(*ty))
            .and_then(|ty| (!matches!(ty, TirType::Unknown)).then(|| ty.label()))
    }
}

impl TirDesign {
    pub(crate) fn relocated(&self, map: &dyn Fn(syl_span::Span) -> syl_span::Span) -> Self {
        Self {
            hir: Arc::new(self.hir.relocated(map)),
            active_widths: self.active_widths.clone(),
            type_table: self.type_table.clone(),
            enum_variant_values: self.enum_variant_values.clone(),
            expr_phases: self.expr_phases.clone(),
            expr_types: self.expr_types.clone(),
            binding_kinds: self.binding_kinds.clone(),
            binding_types: self.binding_types.clone(),
        }
    }
}

/// Resolve layouts for type arguments in software expressions, including const MIR.
pub(crate) struct PackedWidthResolver(
    Arc<HirDesign>,
    std::collections::BTreeSet<syl_hir::DefId>,
    words::WordTypes,
);
impl PackedWidthResolver {
    fn layout_checker(&self) -> super::TypePhaseChecker {
        let checker = super::TypePhaseChecker::new(self.0.clone());
        checker.active_widths.replace(self.1.clone());
        checker
    }

    pub(crate) fn width(&self, owner: syl_hir::DefId, ty: &syl_hir::MirTypeRef) -> Option<u64> {
        let checker = self.layout_checker();
        checker.packed_width(&checker.type_from_mir_type_ref(owner, ty).ok()?)
    }
}
