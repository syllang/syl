//! A claim is a rectangular run in the declaration, with each loop contributing
//! to at most one dimension. A missing end denotes the exact symbolic end of
//! that dimension, never its default parameter value.
use super::super::super::{
    guard_coverage::{GuardCoverage, paths_cover},
    loop_bounds::DriverLoopGuard,
    projection::{PackedProjection, Predicate, ProjectionStep, coverage_choice},
};
use crate::{
    driver::place::DriverObjectTable,
    eir::{EirGuard, EirGuardFrame, EirGuardLabel},
};
use std::collections::BTreeMap;

#[non_exhaustive]
pub(super) enum Part<'a> {
    Field(&'a str),
    Run {
        low: u64,
        end: Option<u64>,
        except: Vec<u64>,
    },
}

impl Part<'_> {
    fn run(low: u64, end: Option<u64>) -> Self {
        Self::Run {
            low,
            end,
            except: Vec::new(),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
struct Axis {
    dimension: usize,
    offset: u64,
}

#[non_exhaustive]
pub(super) struct Claim<'a> {
    parts: Vec<Part<'a>>,
    guard: EirGuard,
    branches: Vec<(&'a EirGuardLabel, Vec<Axis>)>,
    choices: Vec<(Predicate<'a>, bool)>,
}

impl<'a> Claim<'a> {
    pub(super) fn new(
        projection: PackedProjection<'a>,
        guard: &'a EirGuard,
        scope: &EirGuard,
        objects: &'a DriverObjectTable,
    ) -> Option<Self> {
        let inner = guard.frames().strip_prefix(scope.frames())?;
        let mut axes = vec![None; inner.len()];
        let mut parts = Vec::with_capacity(projection.steps.len());
        for step in &projection.steps {
            let part = match *step {
                ProjectionStep::Field(field) => Part::Field(&field.name),
                ProjectionStep::Bits { range, .. } => {
                    Part::run(range.low(), Some(range.high().checked_add(1)?))
                }
                ProjectionStep::Lane { count, index, .. } => {
                    if let Some(i) = index.constant_index() {
                        Part::run(i, Some(i.checked_add(1)?))
                    } else {
                        let (name, _) = index.index_with_offset()?;
                        let (pos, bounds) = DriverLoopGuard::new(guard).named_loop(name)?;
                        let offset = bounds.offset(index)?;
                        // A loop outside the declaration creates another
                        // object. Reusing one loop for two indices only
                        // covers a diagonal, not their Cartesian product.
                        let axis = &mut axes[pos.checked_sub(scope.frames().len())?];
                        if axis.is_some() {
                            return None;
                        }
                        *axis = Some(Axis {
                            dimension: parts.len(),
                            offset,
                        });
                        let end = if count.ends_at(bounds.end(), offset, None) {
                            None
                        } else {
                            Some(bounds.end().value()?.checked_add(offset)?)
                        };
                        Part::run(offset, end)
                    }
                }
            };
            parts.push(part);
        }
        let mut residual = scope.frames().to_vec();
        let mut bindings = Vec::new();
        let mut branches = Vec::new();
        let mut choices = Vec::new();
        for (index, (frame, axis)) in inner.iter().zip(axes).enumerate() {
            match frame {
                EirGuardFrame::Loop { index, .. } => bindings.push((index, axis?)),
                EirGuardFrame::IfThen { label } | EirGuardFrame::IfElse { label } => {
                    let position = scope.frames().len() + index;
                    let (test, positive) = coverage_choice(&projection, guard, position, objects)?;
                    match test {
                        Predicate::Lane { dimension, range } => {
                            let Part::Run { low, end, except } = &mut parts[dimension] else {
                                return None;
                            };
                            *low = (*low).max(range.low);
                            if let Some(stop) = range.end {
                                *end = Some(end.map_or(stop, |old| old.min(stop)));
                            }
                            except.extend(range.except);
                            continue;
                        }
                        Predicate::Source(_) if !bindings.is_empty() => {
                            let relevant = bindings
                                .iter()
                                .filter(|(index, _)| {
                                    objects.may_depend_on(projection.root, label, index)
                                })
                                .map(|(_, axis)| *axis)
                                .collect();
                            branches.push((label, relevant));
                        }
                        _ => {}
                    }
                    choices.push((test, positive));
                    residual.push(frame.clone());
                }
            }
        }
        Some(Self {
            parts,
            guard: EirGuard::from_frames(&residual),
            branches,
            choices,
        })
    }

    pub(super) fn cursor(&self) -> Cursor<'_> {
        Cursor {
            claim: self,
            parts: &self.parts,
        }
    }
}

#[derive(Clone, Copy)]
#[non_exhaustive]
pub(super) struct Cursor<'a> {
    claim: &'a Claim<'a>,
    pub(super) parts: &'a [Part<'a>],
}

impl<'a> Cursor<'a> {
    pub(super) fn includes(&self, index: u64) -> bool {
        !matches!(self.parts.first(), Some(Part::Run{except,..}) if except.contains(&index))
    }

    pub(super) fn advance(self) -> Self {
        // A whole-object assignment also drives every projected child.
        Self {
            parts: self.parts.get(1..).unwrap_or_default(),
            ..self
        }
    }
}

pub(super) fn covered(claims: &[Cursor<'_>], context: &EirGuard) -> bool {
    let mut guards = GuardCoverage::new();
    let mut axes = BTreeMap::new();
    for cursor in claims.iter().filter(|cursor| cursor.parts.is_empty()) {
        // Opposite branches represent complementary choices only for the
        // same iteration. In a branch inside a loop, q[i][j] and q[j][i]
        // cannot fill each other's gaps under different bindings of i.
        for (label, bindings) in &cursor.claim.branches {
            if axes
                .insert(label, bindings)
                .is_some_and(|other| other != bindings)
            {
                return false;
            }
        }
        guards.add(&cursor.claim.guard);
    }
    if guards.covers_under(context) {
        return true;
    }
    let paths = claims
        .iter()
        .filter(|cursor| cursor.parts.is_empty() && !cursor.claim.choices.is_empty())
        .map(|cursor| cursor.claim.choices.as_slice())
        .collect();
    paths_cover(paths, |(key, positive)| Some((key, *positive)))
}
