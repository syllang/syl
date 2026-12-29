//! Coverage of declared fields and dimensions, including mixtures of whole
//! assignments and projections under different compile-time branches.
mod claim;

use super::{
    super::projection::{PackedProjection, ProjectionStep, append_lane},
    CoverageGap, PlaceRoot, Proof,
};
use crate::{
    driver::{
        DriveFact,
        place::{
            DriverBound, DriverField, DriverLayout, DriverObjectTable, DriverPlace, LayoutKind,
        },
    },
    eir::EirGuard,
};
use claim::{Claim, Cursor, Part, covered};
use std::collections::{BTreeMap, BTreeSet};
use syl_hw::ObjectId;
use syl_span::Span;

#[non_exhaustive]
pub(super) struct PackedCoverage<'a> {
    root: ObjectId,
    objects: &'a DriverObjectTable,
    scope: &'a EirGuard,
}

impl<'a> PackedCoverage<'a> {
    pub(super) fn new(root: ObjectId, objects: &'a DriverObjectTable, scope: &'a EirGuard) -> Self {
        Self {
            root,
            objects,
            scope,
        }
    }

    pub(super) fn prove(
        &self,
        drives: impl Iterator<Item = &'a DriveFact>,
        context: &EirGuard,
        read: Option<&DriverPlace>,
    ) -> Proof {
        let Self {
            root,
            objects,
            scope,
        } = *self;
        let (name, layout) = objects.layout(root).ok_or_else(CoverageGap::default)?;
        let mut projected = false;
        let claims: Vec<_> = drives
            .filter(|drive| PlaceRoot::new(drive.target_place()).object_id() == Some(root))
            .filter_map(|drive| {
                let projection = PackedProjection::resolve(drive.target_place(), objects)?;
                projected |= !projection.steps.is_empty();
                Claim::new(projection, drive.guard(), scope, objects)
            })
            .collect();
        let claims: Vec<_> = claims.iter().map(Claim::cursor).collect();
        if !projected {
            return covered(&claims, context)
                .then_some(())
                .ok_or_else(CoverageGap::default);
        }
        let read = read.and_then(|place| PackedProjection::resolve(place, objects));
        let required = read.as_ref().map_or(&[][..], |read| read.steps.as_slice());
        Region {
            name: name.to_owned(),
            field: None,
            context,
        }
        .check(layout, &claims, required)
    }
}

#[non_exhaustive]
struct Region<'a> {
    name: String,
    field: Option<Span>,
    context: &'a EirGuard,
}

impl Region<'_> {
    fn check(
        &self,
        layout: &DriverLayout,
        claims: &[Cursor<'_>],
        required: &[ProjectionStep<'_>],
    ) -> Proof {
        if covered(claims, self.context) {
            return Ok(());
        }
        let (count, element, indexed_view) = match &layout.kind {
            LayoutKind::Bundle(fields) => return self.fields(fields, claims, required),
            LayoutKind::Array {
                count,
                element,
                indexed_view,
                ..
            } => (count, Some(element), *indexed_view),
            LayoutKind::Bits(count) => {
                if claims.iter().all(|claim| claim.parts.is_empty()) {
                    return self.missing();
                }
                (count, None, false)
            }
        };
        let Partition { events, symbolic } = Partition::new(count, required.first(), claims);
        let mut active = BTreeSet::new();
        for (index, changes) in events {
            for (id, added) in changes {
                if added {
                    active.insert(id);
                } else {
                    active.remove(&id);
                }
            }
            let lanes: Vec<_> = active
                .iter()
                .filter(|&&id| claims[id].includes(index))
                .map(|&id| claims[id].advance())
                .collect();
            let mut name = self.name.clone();
            append_lane(&mut name, (!symbolic).then_some(index), indexed_view);
            let child = Self { name, ..*self };
            if let Some(element) = element {
                child.check(element, &lanes, required.get(1..).unwrap_or_default())?;
            } else if !covered(&lanes, self.context) {
                return child.missing();
            }
        }
        Ok(())
    }

    fn missing(&self) -> Proof {
        Err(CoverageGap(
            self.field.map(|span| (self.name.clone(), span)),
        ))
    }

    fn fields(
        &self,
        fields: &[DriverField],
        claims: &[Cursor<'_>],
        required: &[ProjectionStep<'_>],
    ) -> Proof {
        let mut whole = Vec::new();
        let mut members = BTreeMap::<_, Vec<_>>::new();
        for &claim in claims {
            match claim.parts.first() {
                None => whole.push(claim),
                Some(Part::Field(name)) => members.entry(*name).or_default().push(claim.advance()),
                _ => {}
            }
        }
        for field in fields {
            if let Some(ProjectionStep::Field(request)) = required.first()
                && request.name != field.name
            {
                continue;
            }
            let mut parts = members.remove(field.name.as_str()).unwrap_or_default();
            parts.extend_from_slice(&whole);
            let child = Self {
                name: format!("{}.{}", self.name, field.name),
                field: Some(field.span),
                context: self.context,
            };
            child.check(&field.layout, &parts, required.get(1..).unwrap_or_default())?;
        }
        Ok(())
    }
}

/// Partition at claim endpoints, never by unrolling a dimension. A region
/// stays uniform until a driver starts or stops contributing to it.
#[non_exhaustive]
struct Partition {
    events: BTreeMap<u64, Vec<(usize, bool)>>,
    symbolic: bool,
}

impl Partition {
    fn new(
        count: &DriverBound,
        required: Option<&ProjectionStep<'_>>,
        claims: &[Cursor<'_>],
    ) -> Self {
        let selected = match required {
            Some(ProjectionStep::Lane { index, .. }) => index.constant_index().map(|i| (i, i)),
            Some(ProjectionStep::Bits { range, .. }) => Some((range.low(), range.high())),
            _ => None,
        };
        let (low, high) =
            selected.unwrap_or((0, count.value().unwrap_or(u64::MAX).saturating_sub(1)));
        let mut events = BTreeMap::<u64, Vec<(usize, bool)>>::new();
        events.entry(low).or_default();
        for (id, claim) in claims.iter().enumerate() {
            let (start, end) = match claim.parts.first() {
                None => (low, None),
                Some(Part::Run {
                    low: start,
                    end,
                    except,
                }) => {
                    // A point excluded by a guard splits a run into at most
                    // two intervals, regardless of the symbolic array length.
                    for &point in except {
                        if point >= low && point <= high {
                            events.entry(point).or_default();
                            if point < high {
                                events.entry(point + 1).or_default();
                            }
                        }
                    }
                    ((*start).max(low), *end)
                }
                _ => continue,
            };
            if start > high || end.is_some_and(|stop| stop <= start) {
                continue;
            }
            events.entry(start).or_default().push((id, true));
            if let Some(end) = end
                && end <= high
            {
                events.entry(end).or_default().push((id, false));
            }
        }
        Self {
            symbolic: count.value().is_none() && events.len() == 1 && low != high,
            events,
        }
    }
}
