mod packed;

use super::{
    guard_coverage::GuardCoverage,
    loop_bounds::{DriverLoopGuard, PackedElement},
};
use crate::{
    CompileError, DriverError,
    driver::place::{DriverBound, DriverExpr, DriverObjectTable, DriverPlace, DriverStaticRange},
    driver::{CreateFact, CreateKind, DriveFact, ReadFact},
    eir::{EirDesign, EirDirection, EirGuard, EirPort},
};
use std::collections::BTreeMap;
use syl_hw::ObjectId;
use syl_span::Span;

type Proof = Result<(), CoverageGap>;
type GuardProofs<'a> = Vec<(&'a EirGuard, Proof)>;

#[derive(Clone, Default)]
#[non_exhaustive]
pub(super) struct CoverageGap(Option<(String, Span)>);

impl CoverageGap {
    pub(super) fn error(
        self,
        span: Span,
        fallback: impl FnOnce() -> String,
        kind: impl FnOnce(String) -> DriverError,
    ) -> CompileError {
        match self.0 {
            Some((name, field)) => {
                let label = format!("field {name} declared here");
                CompileError::driver_error_with_related(kind(name), span, vec![(field, label)])
            }
            None => CompileError::driver_error(kind(fallback()), span),
        }
    }
}

#[non_exhaustive]
pub(super) struct DriverCompletenessChecker<'a> {
    eir: &'a EirDesign,
    objects: &'a DriverObjectTable,
    drives: &'a [DriveFact],
}

impl<'a> DriverCompletenessChecker<'a> {
    pub(super) fn new(
        eir: &'a EirDesign,
        objects: &'a DriverObjectTable,
        drives: &'a [DriveFact],
    ) -> Self {
        Self {
            eir,
            objects,
            drives,
        }
    }

    pub(super) fn collect_errors(&self) -> Vec<CompileError> {
        let mut errors = Vec::new();
        for module in self.eir.modules() {
            if module.is_extern() {
                continue;
            }
            for port in module.ports() {
                if port.direction() != EirDirection::Out {
                    continue;
                }
                let coverage =
                    PortCoverageChecker::new(module.name(), port, self.objects, self.drives);
                if let Err(gap) = coverage.prove() {
                    errors.push(gap.error(
                        port.origin().span(),
                        || port.name().to_owned(),
                        |name| DriverError::UndrivenOut { name },
                    ));
                }
            }
        }
        errors
    }
}

#[non_exhaustive]
pub(super) struct DriverReadCompletenessChecker<'a> {
    objects: &'a DriverObjectTable,
    drives: &'a [DriveFact],
    reads: &'a [ReadFact],
    creates: &'a [CreateFact],
}

impl<'a> DriverReadCompletenessChecker<'a> {
    pub(super) fn new(
        objects: &'a DriverObjectTable,
        drives: &'a [DriveFact],
        reads: &'a [ReadFact],
        creates: &'a [CreateFact],
    ) -> Self {
        Self {
            objects,
            drives,
            reads,
            creates,
        }
    }

    pub(super) fn collect_errors(&self, proofs: &mut SignalProofs<'a>) -> Vec<CompileError> {
        let mut errors = Vec::new();
        for read in self.reads {
            let Some(root) = PlaceRoot::new(read.source_place()).local_signal(self.creates) else {
                continue;
            };
            let coverage = SignalCoverage::new(root, self.objects, self.drives);
            if let Err(gap) = coverage.prove_read(read, proofs) {
                errors.push(gap.error(
                    read.origin().span(),
                    || read.source_place().display(),
                    |name| DriverError::UndrivenRead { name },
                ));
            }
        }
        errors
    }
}

#[derive(Default)]
#[non_exhaustive]
pub(super) struct SignalProofs<'a> {
    results: BTreeMap<(ObjectId, Option<&'a DriverPlace>), GuardProofs<'a>>,
}

impl<'a> SignalProofs<'a> {
    fn lookup(
        &mut self,
        object: ObjectId,
        guard: &'a EirGuard,
        prove: impl FnOnce() -> Proof,
    ) -> Proof {
        self.lookup_place(object, guard, None, prove)
    }

    fn lookup_place(
        &mut self,
        object: ObjectId,
        guard: &'a EirGuard,
        place: Option<&'a DriverPlace>,
        prove: impl FnOnce() -> Proof,
    ) -> Proof {
        // A proof for a single projected read cannot validate other fields
        // of this object, even when the read guards are identical.
        let entries = self.results.entry((object, place)).or_default();
        if let Some((_, complete)) = entries.iter().find(|(context, _)| *context == guard) {
            return complete.clone();
        }
        let complete = prove();
        entries.push((guard, complete.clone()));
        complete
    }
}

#[non_exhaustive]
struct PortCoverageChecker<'a> {
    module: &'a str,
    port: &'a EirPort,
    objects: &'a DriverObjectTable,
    drives: &'a [DriveFact],
}

impl<'a> PortCoverageChecker<'a> {
    fn new(
        module: &'a str,
        port: &'a EirPort,
        objects: &'a DriverObjectTable,
        drives: &'a [DriveFact],
    ) -> Self {
        Self {
            module,
            port,
            objects,
            drives,
        }
    }

    fn prove(&self) -> Proof {
        let scope = EirGuard::root();
        let id = self
            .objects
            .object_id(self.module, self.port.name(), &scope);
        if self.is_complete(CoverageRoot::new(id)) {
            return Ok(());
        }
        let id = id.ok_or_else(CoverageGap::default)?;
        packed::PackedCoverage::new(id, self.objects, &scope).prove(
            self.drives
                .iter()
                .filter(|drive| drive.module() == self.module),
            &scope,
            None,
        )
    }

    fn is_complete(&self, root: CoverageRoot) -> bool {
        let bound = DriverBound::from_eir_bound(self.port.width_bound());
        let Some(width) = bound.value() else {
            let drives = self
                .drives
                .iter()
                .filter(|drive| drive.module() == self.module);
            let scope = EirGuard::root();
            return SymbolicCoverage::new(self.port.name(), &bound, root, &scope)
                .covers(drives, &scope);
        };
        if width == 0 {
            return false;
        }
        let Some(required_high) = width.checked_sub(1) else {
            return false;
        };
        let required = DriverStaticRange::new(0, required_high);
        let mut claims = Vec::new();
        self.collect_static_claims(root, required, &mut claims);
        SegmentCoverage::new(required, claims).is_complete()
    }

    fn collect_static_claims(
        &self,
        root: CoverageRoot,
        required: DriverStaticRange,
        claims: &mut Vec<CoverageClaim<'a>>,
    ) {
        let extractor = CoverageExtractor::new(self.port.name(), root, required);
        for drive in self.drives {
            if drive.module() != self.module {
                continue;
            }
            if let Some(range) = extractor.range_for(drive.target_place()) {
                claims.push(CoverageClaim::new(range, drive.guard()));
            }
        }
    }
}

#[non_exhaustive]
pub(super) struct SignalCoverage<'a> {
    root: &'a CreateFact,
    objects: &'a DriverObjectTable,
    drives: &'a [DriveFact],
}

impl<'a> SignalCoverage<'a> {
    pub(super) fn new(
        root: &'a CreateFact,
        objects: &'a DriverObjectTable,
        drives: &'a [DriveFact],
    ) -> Self {
        Self {
            root,
            objects,
            drives,
        }
    }

    fn drivers(&self) -> impl Iterator<Item = &'a DriveFact> {
        self.drives
            .iter()
            .filter(|drive| drive.module() == self.root.module())
    }

    pub(super) fn prove(&self, proofs: &mut SignalProofs<'a>) -> Proof {
        let scope = self.root.guard();
        proofs.lookup(self.root.object_id(), scope, || {
            self.prove_under(scope, None)
        })
    }

    fn prove_read(&self, read: &'a ReadFact, proofs: &mut SignalProofs<'a>) -> Proof {
        let guard = read.guard();
        if !guard.frames().starts_with(self.root.guard().frames()) {
            return Err(CoverageGap::default());
        }
        // Cache whole-root proofs (including the first uncovered field)
        // across readers. An individual read can still need fewer lanes.
        if self.prove(proofs).is_ok() {
            return Ok(());
        }
        let whole = proofs.lookup(self.root.object_id(), guard, || {
            self.prove_under(guard, None)
        });
        if whole.is_ok() || matches!(read.source_place(), DriverPlace::Object(_)) {
            return whole;
        }
        let place = Some(read.source_place());
        proofs.lookup_place(self.root.object_id(), guard, place, || {
            self.prove_under(guard, place)
        })
    }

    fn prove_under(&self, context: &EirGuard, read: Option<&DriverPlace>) -> Proof {
        if self.is_complete_under(context, read) {
            return Ok(());
        }
        packed::PackedCoverage::new(self.root.object_id(), self.objects, self.root.guard()).prove(
            self.drivers(),
            context,
            read,
        )
    }

    fn is_complete_under(&self, context: &EirGuard, read: Option<&DriverPlace>) -> bool {
        let root = CoverageRoot::new(Some(self.root.object_id()));
        let Some(bound) = self.objects.width(self.root.object_id()) else {
            return false;
        };
        let Some(width) = bound.value() else {
            return SymbolicCoverage::new(self.root.name(), bound, root, self.root.guard())
                .covers(self.drivers(), context);
        };
        let Some(high) = width.checked_sub(1) else {
            return false;
        };
        // Both the read and each drive are relative to the complete signal.
        // Only clip to the required range after resolving their projections.
        let whole = DriverStaticRange::new(0, high);
        let extractor = CoverageExtractor::new(self.root.name(), root, whole);
        // A dynamic read may reach more than one lane. Require every bit of
        // the root under the read guard. Bounds are checked independently.
        let required = read
            .and_then(|place| extractor.range_for(place))
            .unwrap_or(whole);
        let mut claims = Vec::new();
        for drive in self.drivers() {
            if let Some(range) = extractor.range_for(drive.target_place()) {
                claims.push(CoverageClaim::new(range, drive.guard()));
            }
        }
        SegmentCoverage::new(required, claims).is_complete_under(context)
    }
}

#[derive(Clone, Copy)]
#[non_exhaustive]
struct CoverageRoot {
    object_id: Option<ObjectId>,
}

impl CoverageRoot {
    fn new(object_id: Option<ObjectId>) -> Self {
        Self { object_id }
    }

    fn matches(&self, place: &DriverPlace, fallback_name: &str) -> bool {
        match place {
            DriverPlace::Object(object) => self
                .object_id
                .map(|id| id == object.id())
                .unwrap_or_else(|| object.name() == fallback_name),
            DriverPlace::Slice { .. }
            | DriverPlace::IndexedPartSelect { .. }
            | DriverPlace::Index { .. }
            | DriverPlace::Expr(_) => false,
        }
    }
}

#[non_exhaustive]
struct PlaceRoot<'a> {
    place: &'a DriverPlace,
}

impl<'a> PlaceRoot<'a> {
    fn new(place: &'a DriverPlace) -> Self {
        Self { place }
    }

    fn local_signal<'b>(&self, creates: &'b [CreateFact]) -> Option<&'b CreateFact> {
        let id = self.object_id()?;
        creates
            .iter()
            .find(|create| create.object_id() == id && matches!(create.kind(), CreateKind::Signal))
    }

    fn object_id(&self) -> Option<ObjectId> {
        let mut current = self.place;
        loop {
            match current {
                DriverPlace::Object(object) => return Some(object.id()),
                DriverPlace::Slice { base, .. }
                | DriverPlace::IndexedPartSelect { base, .. }
                | DriverPlace::Index { base, .. } => current = base,
                DriverPlace::Expr(_) => return None,
            }
        }
    }
}

#[derive(Default)]
#[non_exhaustive]
struct LaneGuards {
    fixed: BTreeMap<u64, Vec<EirGuard>>,
    suffixes: BTreeMap<u64, Vec<EirGuard>>,
}

/// A symbolic root can be driven whole on one branch and by generated
/// lanes on another. A shifted loop covers a suffix only if it reaches
/// the exact end of the array. Its leading lanes need separate drivers.
#[non_exhaustive]
struct SymbolicCoverage<'a> {
    root_name: &'a str,
    width: &'a DriverBound,
    root: CoverageRoot,
    scope: &'a EirGuard,
    full_guards: Vec<EirGuard>,
    // Group by element width so different partitions of an object
    // cannot fill each other's gaps.
    words: BTreeMap<Option<&'a DriverBound>, LaneGuards>,
}

impl<'a> SymbolicCoverage<'a> {
    fn new(
        root_name: &'a str,
        width: &'a DriverBound,
        root: CoverageRoot,
        scope: &'a EirGuard,
    ) -> Self {
        Self {
            root_name,
            width,
            root,
            scope,
            full_guards: Vec::new(),
            words: BTreeMap::new(),
        }
    }

    fn covers(mut self, drives: impl Iterator<Item = &'a DriveFact>, context: &EirGuard) -> bool {
        for drive in drives {
            self.add_drive(drive.target_place(), drive.guard());
        }
        self.proves_complete_under(context)
    }

    fn add_drive(&mut self, place: &'a DriverPlace, guard: &'a EirGuard) {
        if self.root.matches(place, self.root_name) {
            self.full_guards.push(guard.clone());
            return;
        }
        let Some(element) = PackedElement::new(place) else {
            return;
        };
        if !self.root.matches(element.base, self.root_name) {
            return;
        }
        if let Some(i) = element.index.constant_index() {
            self.words
                .entry(element.word)
                .or_default()
                .fixed
                .entry(i)
                .or_default()
                .push(guard.clone());
            return;
        }
        let Some(loop_context) = DriverLoopGuard::new(guard).single_loop_after(self.scope) else {
            return;
        };
        let bounds = loop_context.bounds();
        if let Some(offset) = bounds.offset(element.index)
            && self.width.ends_at(bounds.end(), offset, element.word)
        {
            let guard = loop_context.into_residual_guard();
            if offset == 0 {
                self.full_guards.push(guard);
            } else {
                self.words
                    .entry(element.word)
                    .or_default()
                    .suffixes
                    .entry(offset)
                    .or_default()
                    .push(guard);
            }
        }
    }

    fn proves_complete_under(&self, context: &EirGuard) -> bool {
        let covers = |extra: &[EirGuard]| {
            let mut guards = GuardCoverage::new();
            for guard in self.full_guards.iter().chain(extra) {
                guards.add(guard);
            }
            guards.covers_under(context)
        };
        covers(&[])
            || self.words.iter().any(|(word, lanes)| {
                // Never iterate over a parameter value or an unbounded range.
                let prefix = |count| {
                    count <= lanes.fixed.len() as u64
                        && (0..count)
                            .all(|i| lanes.fixed.get(&i).is_some_and(|guards| covers(guards)))
                };
                word.and_then(|width| self.width.element_count(width))
                    .is_some_and(prefix)
                    || lanes
                        .suffixes
                        .iter()
                        .any(|(&offset, guards)| covers(guards) && prefix(offset))
            })
    }
}

#[non_exhaustive]
struct CoverageExtractor<'a> {
    root: &'a str,
    root_object: CoverageRoot,
    root_range: DriverStaticRange,
}

impl<'a> CoverageExtractor<'a> {
    fn new(root: &'a str, root_object: CoverageRoot, root_range: DriverStaticRange) -> Self {
        Self {
            root,
            root_object,
            root_range,
        }
    }

    fn range_for(&self, place: &DriverPlace) -> Option<DriverStaticRange> {
        match place {
            DriverPlace::Object(_) if self.root_object.matches(place, self.root) => {
                Some(self.root_range)
            }
            DriverPlace::Slice { base, range } => {
                let base_range = self.base_range_for(base)?;
                let relative = range.static_range()?;
                self.apply_relative_range(base_range, relative)
            }
            DriverPlace::IndexedPartSelect { base, index, width } => {
                let base_range = self.base_range_for(base)?;
                let relative = DriverStaticRange::from_indexed_part(index, width)?;
                self.apply_relative_range(base_range, relative)
            }
            DriverPlace::Index { base, index } => {
                let base_range = self.base_range_for(base)?;
                let relative = self.index_range(index)?;
                self.apply_relative_range(base_range, relative)
            }
            DriverPlace::Object(_) | DriverPlace::Expr(_) => None,
        }
    }

    fn base_range_for(&self, place: &DriverPlace) -> Option<DriverStaticRange> {
        self.range_for(place)
    }

    fn index_range(&self, index: &DriverExpr) -> Option<DriverStaticRange> {
        let index = index.constant_index()?;
        Some(DriverStaticRange::new(index, index))
    }

    fn apply_relative_range(
        &self,
        base: DriverStaticRange,
        relative: DriverStaticRange,
    ) -> Option<DriverStaticRange> {
        let base_width = base.checked_width()?;
        if relative.high() >= base_width {
            return None;
        }
        let low = base.low().checked_add(relative.low())?;
        let high = base.low().checked_add(relative.high())?;
        Some(DriverStaticRange::new(low, high))
    }
}

#[non_exhaustive]
struct CoverageClaim<'a> {
    range: DriverStaticRange,
    guard: &'a EirGuard,
}

impl<'a> CoverageClaim<'a> {
    fn new(range: DriverStaticRange, guard: &'a EirGuard) -> Self {
        Self { range, guard }
    }

    fn clipped_to(&self, required: DriverStaticRange) -> Option<Self> {
        let low = self.range.low().max(required.low());
        let high = self.range.high().min(required.high());
        if low > high {
            return None;
        }
        Some(Self::new(DriverStaticRange::new(low, high), self.guard))
    }
}

#[non_exhaustive]
struct SegmentCoverage<'a> {
    required: DriverStaticRange,
    claims: Vec<CoverageClaim<'a>>,
}

impl<'a> SegmentCoverage<'a> {
    fn new(required: DriverStaticRange, claims: Vec<CoverageClaim<'a>>) -> Self {
        Self { required, claims }
    }

    fn is_complete(&self) -> bool {
        self.is_complete_with(|guards| guards.covers_unconditionally())
    }

    fn is_complete_under(&self, context: &EirGuard) -> bool {
        self.is_complete_with(|guards| guards.covers_under(context))
    }

    fn is_complete_with(&self, mut covers: impl FnMut(&GuardCoverage<'a>) -> bool) -> bool {
        let mut boundaries = CoverageBoundaries::new(self.required);
        let mut clipped = Vec::new();
        for claim in &self.claims {
            if let Some(claim) = claim.clipped_to(self.required) {
                boundaries.add_claim(&claim);
                clipped.push(claim);
            }
        }
        let segments = boundaries.into_segments();
        !segments.is_empty()
            && segments
                .iter()
                .all(|segment| self.segment_is_covered(*segment, &clipped, &mut covers))
    }

    fn segment_is_covered(
        &self,
        segment: DriverStaticRange,
        claims: &[CoverageClaim<'a>],
        covers: &mut impl FnMut(&GuardCoverage<'a>) -> bool,
    ) -> bool {
        let mut guards = GuardCoverage::new();
        for claim in claims {
            if claim.range.contains_range(&segment) {
                guards.add(claim.guard);
            }
        }
        covers(&guards)
    }
}

#[non_exhaustive]
struct CoverageBoundaries {
    required: DriverStaticRange,
    points: Vec<u64>,
}

impl CoverageBoundaries {
    fn new(required: DriverStaticRange) -> Self {
        let mut points = vec![required.low()];
        if let Some(end) = required.high().checked_add(1) {
            points.push(end);
        }
        Self { required, points }
    }

    fn add_claim(&mut self, claim: &CoverageClaim<'_>) {
        self.points.push(claim.range.low());
        if let Some(end) = claim.range.high().checked_add(1) {
            self.points.push(end);
        }
    }

    fn into_segments(mut self) -> Vec<DriverStaticRange> {
        self.points.sort_unstable();
        self.points.dedup();
        let mut segments = Vec::new();
        for window in self.points.windows(2) {
            let [start, end] = window else {
                continue;
            };
            if start >= end {
                continue;
            }
            let Some(high) = end.checked_sub(1) else {
                continue;
            };
            let segment = DriverStaticRange::new(*start, high);
            if self.required.contains_range(&segment) {
                segments.push(segment);
            }
        }
        segments
    }
}

#[cfg(test)]
mod tests;
