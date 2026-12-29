//! Declared shape before flattening into a packed wire. Array lengths stay
//! symbolic, and fields retain their declaration spans for driver diagnostics.
use super::EirExpr;
use syl_span::Span;

#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub(crate) enum PackedLayout {
    Bits(EirExpr),
    Array {
        count: EirExpr,
        element: Box<Self>,
        // A flattened view field is indexed as bus[i].field in the source.
        indexed_view: bool,
    },
    Bundle(Vec<PackedField>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub(crate) struct PackedField {
    pub(crate) name: String,
    pub(crate) span: Span,
    pub(crate) layout: PackedLayout,
}
