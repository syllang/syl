//! Normalize declared widths with the same arithmetic used for driver places.
//! In particular, neither array counts nor field offsets use parameter defaults.
use super::{DriverBitRange, DriverBound, DriverBoundFormula as Formula};
use crate::eir::layout::PackedLayout;
use syl_span::Span;

#[non_exhaustive]
pub(crate) struct DriverLayout {
    width: Formula,
    pub(crate) kind: LayoutKind,
}

#[non_exhaustive]
pub(crate) enum LayoutKind {
    Bits(DriverBound),
    Array {
        count: DriverBound,
        extent_name: Option<String>,
        element: Box<DriverLayout>,
        indexed_view: bool,
    },
    Bundle(Vec<DriverField>),
}

#[non_exhaustive]
pub(crate) struct DriverField {
    pub(crate) name: String,
    pub(crate) span: Span,
    pub(crate) layout: DriverLayout,
    low: Formula,
    high: Formula,
}

impl DriverLayout {
    pub(crate) fn new(layout: &PackedLayout, expected: &DriverBound) -> Option<Self> {
        let result = Self::lower(layout, &Formula::zero())?;
        (result.width == *expected.formula.as_ref()?).then_some(result)
    }

    fn lower(layout: &PackedLayout, base: &Formula) -> Option<Self> {
        let (width, kind) = match layout {
            PackedLayout::Bits(expr) => {
                let bits = DriverBound::from_eir_expr(expr);
                (bits.formula.clone()?, LayoutKind::Bits(bits))
            }
            PackedLayout::Array {
                count,
                element,
                indexed_view,
            } => {
                // Keep a direct name distinct from an arithmetic expression
                // that happens to normalize to the same polynomial.
                let extent_name = match count {
                    crate::eir::EirExpr::Ident(name) => Some(name.clone()),
                    _ => None,
                };
                let count = DriverBound::from_eir_expr(count);
                // Indexing starts a new part-select. Offsets in the element
                // are relative to it even if the array is a bundle field.
                let element = Box::new(Self::lower(element, &Formula::zero())?);
                let width = count.formula.as_ref()?.multiply(&element.width)?;
                (
                    width,
                    LayoutKind::Array {
                        count,
                        extent_name,
                        element,
                        indexed_view: *indexed_view,
                    },
                )
            }
            PackedLayout::Bundle(fields) => {
                let mut members = Vec::with_capacity(fields.len());
                let mut low = base.clone();
                // The last field is least significant. Nested field selections
                // compose into a single EIR slice, so preserve their absolute
                // offsets up to the nearest array index.
                for field in fields.iter().rev() {
                    let layout = Self::lower(&field.layout, &low)?;
                    let next = low.add(&layout.width)?;
                    members.push(DriverField {
                        name: field.name.clone(),
                        span: field.span,
                        layout,
                        low,
                        high: next.subtract(&Formula::from_constant(1))?,
                    });
                    low = next;
                }
                members.reverse();
                (low.subtract(base)?, LayoutKind::Bundle(members))
            }
        };
        (!width.is_zero()).then_some(Self { width, kind })
    }

    pub(crate) fn matches_stride(&self, stride: Option<&DriverBound>) -> bool {
        match stride {
            Some(width) => width.formula.as_ref() == Some(&self.width),
            None => self.width.constant_value() == Some(1),
        }
    }

    pub(crate) fn field_path<'a>(
        &'a self,
        range: &DriverBitRange,
        path: &mut Vec<&'a DriverField>,
    ) -> bool {
        let LayoutKind::Bundle(fields) = &self.kind else {
            return false;
        };
        for field in fields {
            path.push(field);
            // A one-field wrapper shares its entire interval with its
            // child. Resolve the deepest such child so a following index
            // still sees the underlying array or word.
            if field.layout.field_path(range, path)
                || (range.low.formula.as_ref() == Some(&field.low)
                    && range.high.formula.as_ref() == Some(&field.high))
            {
                return true;
            }
            path.pop();
        }
        false
    }
}
