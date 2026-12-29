//! Recover the declaration-relative dimensions of a packed place. A field
//! lookup must match both ends of its slice. An array index must use exactly
//! the declared stride. Width equality by itself does not identify a lane.
mod conditions;
mod neighbor;

use super::{guard::DriverGuardSet, loop_bounds::DriverLoopGuard};
use crate::{
    driver::DriveFact,
    driver::place::{
        DriverBound, DriverExpr, DriverField, DriverObjectTable, DriverPlace, DriverStaticRange,
        LayoutKind,
    },
    eir::{EirExpr, EirGuard},
};
pub(super) use conditions::{Predicate, coverage_choice};
use std::fmt::Write as _;
use syl_hw::ObjectId;
use syl_span::Span;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Access {
    Read,
    Write,
}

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
        extent_name: Option<&'a str>,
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
                    let (count, extent_name, indexed_view) = match &layout.kind {
                        LayoutKind::Array {
                            count,
                            extent_name,
                            element,
                            indexed_view,
                        } if element.matches_stride(stride) => {
                            layout = element;
                            (count, extent_name.as_deref(), *indexed_view)
                        }
                        LayoutKind::Bits(count) if stride.is_none() && selectors.is_empty() => {
                            (count, None, false)
                        }
                        _ => return None,
                    };
                    steps.push(ProjectionStep::Lane {
                        count,
                        extent_name,
                        index,
                        indexed_view,
                    });
                }
                DriverPlace::Object(_) | DriverPlace::Expr(_) => return None,
            }
        }
        Some(Self { root, name, steps })
    }

    pub(super) fn within_bounds(
        &self,
        guard: &EirGuard,
        objects: &DriverObjectTable,
        access: Access,
    ) -> bool {
        self.steps.iter().all(|step| match step {
            ProjectionStep::Field(_) => true,
            ProjectionStep::Lane {
                count,
                index,
                extent_name,
                ..
            } => {
                if let Some(i) = index.constant_index() {
                    return fits_index(count, i);
                }
                if access == Access::Read
                    && matches!(index, DriverExpr::Binary { .. })
                    && let Some(extent) = extent_name
                    && neighbor::within_bounds(self.root, index, extent, guard, objects)
                {
                    return true;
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

    /// A generated suffix at any dimension cannot overlap a fixed lane
    /// strictly below its start. Two generated indices might still alias
    /// on different iterations, including when their offsets differ.
    pub(super) fn disjoint(
        left: &'a DriveFact,
        right: &'a DriveFact,
        objects: &'a DriverObjectTable,
    ) -> bool {
        let opposite = DriverGuardSet::new(left.guard(), right.guard()).opposite_position();
        if opposite == Some(0) {
            return true;
        }
        let (Some(a), Some(b)) = (
            Self::resolve(left.target_place(), objects),
            Self::resolve(right.target_place(), objects),
        ) else {
            return opposite.is_some();
        };
        if a.root != b.root {
            return false;
        }
        // Opposite branches of the same if are exclusive in one iteration.
        // At a transposed or shifted destination, a different iteration can
        // take the other branch and still address the same projected field.
        if let Some(pos) = opposite
            && !conditions::selects_lane(&a, left.guard(), pos, objects)
            && !conditions::selects_lane(&b, right.guard(), pos, objects)
        {
            return true;
        }
        for (first, second) in a.steps.iter().zip(&b.steps) {
            match (first, second) {
                (ProjectionStep::Field(x), ProjectionStep::Field(y)) => {
                    if x.name != y.name {
                        return true;
                    }
                }
                (ProjectionStep::Lane { index: x, .. }, ProjectionStep::Lane { index: y, .. }) => {
                    let (fixed, variable, guard) = match (x.constant_index(), y.constant_index()) {
                        (Some(i), None) => (i, y, right.guard()),
                        (None, Some(i)) => (i, x, left.guard()),
                        _ => continue,
                    };
                    if let Some((name, _)) = variable.index_with_offset()
                        && let Some((_, bounds)) = DriverLoopGuard::new(guard).named_loop(name)
                        && bounds.offset(variable).is_some_and(|offset| fixed < offset)
                    {
                        return true;
                    }
                }
                _ => break,
            }
        }
        conditions::exclusive(&a, left.guard(), &b, right.guard(), objects)
    }

    /// Report the narrower field when one writer assigns a whole element.
    pub(super) fn conflict_field(
        current: &'a DriverPlace,
        previous: &'a DriverPlace,
        objects: &'a DriverObjectTable,
    ) -> Option<(String, Span)> {
        let current = Self::resolve(current, objects);
        let previous = Self::resolve(previous, objects);
        let (projection, other) = match (&current, &previous) {
            (Some(a), Some(b)) if b.steps.len() > a.steps.len() => (b, Some(a)),
            (Some(a), b) => (a, b.as_ref()),
            (None, b) => (b.as_ref()?, None),
        };
        projection.field_location(other)
    }

    fn field_location(&self, other: Option<&Self>) -> Option<(String, Span)> {
        let mut name = self.name.to_owned();
        let mut span = None;
        for (position, step) in self.steps.iter().enumerate() {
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
                    let fixed = index.constant_index().or_else(|| {
                        let ProjectionStep::Lane { index, .. } = other?.steps.get(position)? else {
                            return None;
                        };
                        index.constant_index()
                    });
                    append_lane(&mut name, fixed, *indexed_view);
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
