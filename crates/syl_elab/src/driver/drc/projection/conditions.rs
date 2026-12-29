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
    Lane { dimension: usize, range: LaneRange },
}

/// Half-open interval in destination coordinates, with at most one
/// excluded point for a negated equality. The actual loop may end earlier.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
#[non_exhaustive]
pub(in crate::driver::drc) struct LaneRange {
    pub(in crate::driver::drc) low: u64,
    pub(in crate::driver::drc) end: Option<u64>,
    pub(in crate::driver::drc) except: Option<u64>,
}

impl LaneRange {
    fn new(offset: u64, test: &StaticTest, positive: bool) -> Option<Self> {
        let mut range = Self {
            low: offset,
            end: None,
            except: None,
        };
        match test {
            StaticTest::Equals(_, n) => {
                let point = offset.checked_add(*n)?;
                if positive {
                    range.low = point;
                    range.end = Some(point.checked_add(1)?);
                } else {
                    range.except = Some(point);
                }
            }
            StaticTest::Before(_, n) => {
                let boundary = offset.checked_add(*n)?;
                if positive {
                    range.end = Some(boundary);
                } else {
                    range.low = boundary;
                }
            }
            _ => return None,
        }
        Some(range)
    }

    fn contains(&self, index: u64) -> bool {
        index >= self.low && self.end.is_none_or(|end| index < end) && self.except != Some(index)
    }

    fn disjoint(&self, other: &Self) -> bool {
        // The lowest common point can be excluded by either interval.
        let mut low = self.low.max(other.low);
        let mut exceptions = [self.except, other.except];
        exceptions.sort_unstable();
        for point in exceptions.into_iter().flatten() {
            if point == low {
                let Some(next) = low.checked_add(1) else {
                    return true;
                };
                low = next;
            }
        }
        !self.contains(low) || !other.contains(low)
    }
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
            StaticTest::Equals(name, _) | StaticTest::Before(name, _) => {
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
                    range: LaneRange::new(offset, &choice.test, choice.positive == then)?,
                }
            }
            _ => return None,
        };
        Some((test, choice.positive == then))
    }
}

impl Predicate<'_> {
    fn excludes(&self, other: &PackedProjection<'_>, guard: &EirGuard) -> bool {
        let Self::Lane { dimension, range } = self else {
            return false;
        };
        let Some(ProjectionStep::Lane { index, .. }) = other.steps.get(*dimension) else {
            return false;
        };
        if let Some(fixed) = index.constant_index() {
            return !range.contains(fixed);
        }
        let Some((name, _)) = index.index_with_offset() else {
            return false;
        };
        DriverLoopGuard::new(guard)
            .named_loop(name)
            .and_then(|(_, bounds)| bounds.offset(index))
            .is_some_and(|offset| range.end.is_some_and(|end| end <= offset))
    }

    fn incompatible(&self, positive: bool, other: &Self, sign: bool) -> bool {
        match (self, other) {
            (
                Self::Lane {
                    dimension: a,
                    range: x,
                },
                Self::Lane {
                    dimension: b,
                    range: y,
                },
            ) => a == b && x.disjoint(y),
            _ => self == other && positive != sign,
        }
    }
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
    b.clone().any(|(test, _)| test.excludes(left, left_guard))
        || a.any(|(test, positive)| {
            test.excludes(right, right_guard)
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
