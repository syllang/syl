use crate::tir::{TirGenericArg, TirType, TypePhaseChecker};
use std::collections::BTreeSet;
use syl_hir::DefId;

impl TypePhaseChecker {
    /// The capability pass sees the directions of a directly declared view.
    /// A view inside one packed pin has no independently checked directions.
    pub(super) fn has_hidden_port_view(&self, ty: &TirType, direct_view: bool) -> bool {
        let mut active = BTreeSet::new();
        if direct_view && let TirType::View { base, view } = ty.endpoint_element() {
            let selected = base
                .definition()
                .and_then(|def| self.hir.interfaces().get(&def))
                .and_then(|item| item.views.iter().find(|decl| decl.name == *view));
            // Fields omitted from the selected view produce no pins.
            return selected.is_some_and(|decl| {
                decl.fields.iter().any(|field| {
                    self.field_type_for(base, &field.name)
                        .is_some_and(|field| self.packed_view(&field, &mut active))
                })
            });
        }
        self.packed_view(ty, &mut active)
    }

    fn packed_view(&self, ty: &TirType, active: &mut BTreeSet<DefId>) -> bool {
        let def = match ty {
            TirType::Array { elem, .. } => return self.packed_view(elem, active),
            TirType::View { .. } => return true,
            TirType::Named { def: Some(def), .. } => *def,
            _ => return false,
        };
        // Avoid expanding recursive declarations. Repeated generic containers
        // can still carry an endpoint in a concrete type argument.
        if !active.insert(def) {
            return ty.generic_args().iter().any(
                |arg| matches!(arg, TirGenericArg::Type(inner) if self.packed_view(inner, active)),
            );
        }
        let fields = self
            .hir
            .bundles()
            .get(&def)
            .map(|item| &item.fields)
            .or_else(|| self.hir.structs().get(&def).map(|item| &item.fields))
            .or_else(|| self.hir.interfaces().get(&def).map(|item| &item.fields));
        let hidden = fields.is_some_and(|fields| {
            fields.iter().any(|field| {
                self.field_type_from_decl(ty, &field.ty)
                    .is_some_and(|field| self.packed_view(&field, active))
            })
        });
        active.remove(&def);
        hidden
    }
}
