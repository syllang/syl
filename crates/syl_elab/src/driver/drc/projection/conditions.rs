//! Two separately written tests can be complementary. Relative to a single
//! object, a generated index has meaning only at its projected dimension and
//! offset. Matching names, loop lengths or default parameter values do not
//! establish that relationship.
use super::{DriverLoopGuard, PackedProjection, ProjectionStep};
use crate::{
    driver::place::{DriverObjectTable, StaticTest},
    eir::{EirGuard, EirGuardFrame, EirGuardLabel},
};

#[derive(PartialEq, Eq, PartialOrd, Ord)]
#[non_exhaustive]
pub(in crate::driver::drc) enum Predicate<'a> {
    Source(&'a EirGuardLabel),
    Parameter(&'a str),
    Lane { dimension: usize, point: u64 },
}

impl<'a> Predicate<'a> {
    fn at(
        target: &PackedProjection<'_>,
        guard: &EirGuard,
        position: usize,
        objects: &'a DriverObjectTable,
    ) -> Option<(Self, bool)> {
        let (label, then) = match guard.frames().get(position)? {
            EirGuardFrame::IfThen { label } => (label, true),
            EirGuardFrame::IfElse { label } => (label, false),
            _ => return None,
        };
        let choice = objects.choice(target.root, label)?;
        let loops = DriverLoopGuard::new(guard);
        let test = match &choice.test {
            StaticTest::Parameter(name) if loops.named_loop(name).is_none() => {
                Self::Parameter(name)
            }
            StaticTest::Equals(name, value) => {
                let (pos, bounds) = loops.named_loop(name)?;
                if pos >= position {
                    return None;
                }
                let (dimension, offset) =
                    target.steps.iter().enumerate().find_map(|(i, step)| {
                        let ProjectionStep::Lane { index, .. } = step else {
                            return None;
                        };
                        Some((i, bounds.offset(index)?))
                    })?;
                Self::Lane {
                    dimension,
                    point: offset.checked_add(*value)?,
                }
            }
            _ => return None,
        };
        Some((test, choice.positive == then))
    }
}

impl Predicate<'_> {
    fn excludes(&self, positive: bool, other: &PackedProjection<'_>) -> bool {
        let Self::Lane { dimension, point } = self else {
            return false;
        };
        let Some(ProjectionStep::Lane { index, .. }) = other.steps.get(*dimension) else {
            return false;
        };
        index
            .constant_index()
            .is_some_and(|fixed| (fixed == *point) != positive)
    }

    fn incompatible(&self, positive: bool, other: &Self, sign: bool) -> bool {
        if self == other {
            return positive != sign;
        }
        matches!(
            (self, other),
            (Self::Lane { dimension: x, .. }, Self::Lane { dimension: y, .. })
                if x == y && positive && sign
        )
    }
}

pub(super) fn selects_lane(
    target: &PackedProjection<'_>,
    guard: &EirGuard,
    position: usize,
    objects: &DriverObjectTable,
) -> bool {
    matches!(
        Predicate::at(target, guard, position, objects),
        Some((Predicate::Lane { .. }, _))
    )
}

pub(super) fn exclusive(
    left: &PackedProjection<'_>,
    left_guard: &EirGuard,
    right: &PackedProjection<'_>,
    right_guard: &EirGuard,
    objects: &DriverObjectTable,
) -> bool {
    let mut a =
        (0..left_guard.frames().len()).filter_map(|i| Predicate::at(left, left_guard, i, objects));
    let b = (0..right_guard.frames().len())
        .filter_map(|i| Predicate::at(right, right_guard, i, objects));
    b.clone().any(|(test, sign)| test.excludes(sign, left))
        || a.any(|(test, positive)| {
            test.excludes(positive, right)
                || b.clone()
                    .any(|(other, sign)| test.incompatible(positive, &other, sign))
        })
}

/// Preserve identity for every test outside the supported subset.
pub(in crate::driver::drc) fn coverage_choice<'a>(
    projection: &PackedProjection<'_>,
    guard: &'a EirGuard,
    position: usize,
    objects: &'a DriverObjectTable,
) -> Option<(Predicate<'a>, bool)> {
    Predicate::at(projection, guard, position, objects).or_else(|| {
        match guard.frames().get(position)? {
            EirGuardFrame::IfThen { label } => Some((Predicate::Source(label), true)),
            EirGuardFrame::IfElse { label } => Some((Predicate::Source(label), false)),
            EirGuardFrame::Loop { .. } => None,
        }
    })
}
