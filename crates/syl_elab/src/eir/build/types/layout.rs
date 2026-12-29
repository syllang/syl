use super::EirBuilder;
use crate::{
    eir::layout::{PackedField, PackedLayout},
    mir::MirTypeRef,
};
use syl_hir::DefId;

impl<C: crate::const_eval::ConstValueElaborator + ?Sized> EirBuilder<'_, C> {
    pub(in crate::eir::build) fn packed_view_layout(
        &self,
        owner: Option<DefId>,
        ty: &MirTypeRef,
        arrayed: bool,
    ) -> Option<PackedLayout> {
        let mut layout = self.packed_layout(owner, ty)?;
        if let PackedLayout::Array { indexed_view, .. } = &mut layout {
            *indexed_view = arrayed;
        }
        Some(layout)
    }

    pub(in crate::eir::build) fn packed_layout(
        &self,
        owner: Option<DefId>,
        ty: &MirTypeRef,
    ) -> Option<PackedLayout> {
        if let Some((len, element)) = ty.array() {
            return Some(PackedLayout::Array {
                indexed_view: false,
                count: self.dimension_bound(owner, len, false).expr().clone(),
                element: Box::new(self.packed_element(owner, element)),
            });
        }
        let bundle = self.bundle_for_type(owner, ty)?;
        let fields = bundle
            .fields
            .iter()
            .map(|field| {
                let field_ty = self.subst_field_type(owner, ty, &field.ty);
                PackedField {
                    name: field.name.clone(),
                    span: field.span,
                    layout: self.packed_element(owner, &field_ty),
                }
            })
            .collect();
        Some(PackedLayout::Bundle(fields))
    }

    fn packed_element(&self, owner: Option<DefId>, ty: &MirTypeRef) -> PackedLayout {
        self.packed_layout(owner, ty)
            .unwrap_or_else(|| PackedLayout::Bits(self.width_expr(owner, ty)))
    }
}
