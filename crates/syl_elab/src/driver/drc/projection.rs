//! Recover the declaration-relative dimensions of a packed place. A field
//! lookup must match both ends of its slice. An array index must use exactly
//! the declared stride. Width equality by itself does not identify a lane.
use super::loop_bounds::DriverLoopGuard;
use crate::{
    driver::place::{
        DriverBound, DriverExpr, DriverField, DriverObjectTable, DriverPlace, DriverStaticRange,
        LayoutKind,
    },
    eir::{EirExpr, EirGuard},
};
use std::fmt::Write as _;
use syl_hw::ObjectId;
use syl_span::Span;

#[non_exhaustive]
pub(super) struct PackedProjection<'a> {
    pub(super) root: ObjectId,
    name: &'a str,
    pub(super) steps: Vec<ProjectionStep<'a>>,
}

#[non_exhaustive]
pub(super) enum ProjectionStep<'a> {
    Field(&'a DriverField),
    Lane {
        count: &'a DriverBound,
        index: &'a DriverExpr,
        indexed_view: bool,
    },
    Bits {
        count: &'a DriverBound,
        range: DriverStaticRange,
    },
}

impl<'a> PackedProjection<'a> {
    pub(super) fn resolve(place: &'a DriverPlace, objects: &'a DriverObjectTable) -> Option<Self> {
        let mut current = place;
        let mut selectors = Vec::new();
        let root = loop {
            match current {
                DriverPlace::Object(object) => break object.id(),
                DriverPlace::Slice { base, .. }
                | DriverPlace::IndexedPartSelect { base, .. }
                | DriverPlace::Index { base, .. } => {
                    selectors.push(current);
                    current = base;
                }
                DriverPlace::Expr(_) => return None,
            }
        };
        let (name, mut layout) = objects.layout(root)?;
        let mut steps = Vec::with_capacity(selectors.len());
        while let Some(selector) = selectors.pop() {
            match selector {
                DriverPlace::Slice { range, .. } => {
                    if let LayoutKind::Bits(count) = &layout.kind {
                        if !selectors.is_empty() {
                            return None;
                        }
                        steps.push(ProjectionStep::Bits {
                            count,
                            range: range.static_range()?,
                        });
                        break;
                    }
                    let mut fields = Vec::new();
                    if !layout.field_path(range, &mut fields) {
                        return None;
                    }
                    for field in fields {
                        steps.push(ProjectionStep::Field(field));
                        layout = &field.layout;
                    }
                }
                DriverPlace::Index { index, .. } | DriverPlace::IndexedPartSelect { index, .. } => {
                    let stride = match selector {
                        DriverPlace::IndexedPartSelect { width, .. } => Some(width),
                        _ => None,
                    };
                    let (count, indexed_view) = match &layout.kind {
                        LayoutKind::Array {
                            count,
                            element,
                            indexed_view,
                        } if element.matches_stride(stride) => {
                            layout = element;
                            (count, *indexed_view)
                        }
                        LayoutKind::Bits(count) if stride.is_none() && selectors.is_empty() => {
                            (count, false)
                        }
                        _ => return None,
                    };
                    steps.push(ProjectionStep::Lane {
                        count,
                        index,
                        indexed_view,
                    });
                }
                DriverPlace::Object(_) | DriverPlace::Expr(_) => return None,
            }
        }
        Some(Self { root, name, steps })
    }

    pub(super) fn within_bounds(&self, guard: &EirGuard, objects: &DriverObjectTable) -> bool {
        self.steps.iter().all(|step| match step {
            ProjectionStep::Field(_) => true,
            ProjectionStep::Lane { count, index, .. } => {
                if let Some(i) = index.constant_index() {
                    return fits_index(count, i);
                }
                let Some((name, offset)) = index.index_with_offset() else {
                    return false;
                };
                if let Some((_, bounds)) = DriverLoopGuard::new(guard).named_loop(name) {
                    return bounds.offset(index).is_some()
                        && count.fits_elements(bounds.end(), offset, None);
                }
                objects.is_parameter(self.root, name, guard)
                    && offset.checked_add(1).is_some_and(|after| {
                        let index = DriverBound::from_eir_expr(&EirExpr::ident(name));
                        count.fits_elements(&index, after, None)
                    })
            }
            ProjectionStep::Bits { count, range } => fits_index(count, range.high()),
        })
    }

    /// Report the narrower field when one writer assigns a whole element.
    pub(super) fn conflict_field(
        current: &'a DriverPlace,
        previous: &'a DriverPlace,
        objects: &'a DriverObjectTable,
    ) -> Option<(String, Span)> {
        [previous, current]
            .into_iter()
            .filter_map(|place| Self::resolve(place, objects))
            .filter_map(|projection| Some((projection.steps.len(), projection.field_location()?)))
            .max_by_key(|(depth, _)| *depth)
            .map(|(_, field)| field)
    }

    fn field_location(&self) -> Option<(String, Span)> {
        let mut name = self.name.to_owned();
        let mut span = None;
        for step in &self.steps {
            match step {
                ProjectionStep::Field(member) => {
                    name.push('.');
                    name.push_str(&member.name);
                    span = Some(member.span);
                }
                ProjectionStep::Lane {
                    index,
                    indexed_view,
                    ..
                } => {
                    append_lane(&mut name, index.constant_index(), *indexed_view);
                }
                ProjectionStep::Bits { range, .. } => {
                    write!(name, "[{}:{}]", range.high(), range.low()).ok()?
                }
            }
        }
        Some((name, span?))
    }
}

pub(super) fn append_lane(name: &mut String, index: Option<u64>, indexed_view: bool) {
    let lane = index.map_or_else(|| "[*]".to_string(), |i| format!("[{i}]"));
    if indexed_view && let Some(field) = name.rfind('.') {
        name.insert_str(field, &lane);
    } else {
        name.push_str(&lane);
    }
}

fn fits_index(count: &DriverBound, i: u64) -> bool {
    match count.value() {
        Some(n) => i < n,
        None => count.fits_elements(&DriverBound::from_eir_expr(&EirExpr::Int(i)), 1, None),
    }
}
