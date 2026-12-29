mod instances;
pub(crate) use instances::check_instance;

use std::{cell::OnceCell, collections::BTreeMap};

use crate::{
    CompileError, DriverError,
    driver::{
        DriveEffect, DriveFact, ReadFact,
        place::{DriverBound, DriverExpr, DriverObjectTable, DriverPlace, DriverStaticRange},
    },
    eir::{EirDesign, EirExpr, EirGuard, EirGuardFrame, EirGuardLabel, EirOrigin},
};

use super::{
    loop_bounds::{DriverLoopBounds, DriverLoopGuard, PackedElement},
    projection::{Access, PackedProjection},
};

impl ReadFact {
    // Use the same projection for declaration, placement and explicit top checks.
    pub(super) fn bounds_place(&self) -> &DriverPlace {
        // Memory addresses have already been separated from packed reads.
        // Reading bit zero of a single-bit selection preserves that bit.
        let mut source = self.source_place();
        while let DriverPlace::Index { base, index } = source
            && matches!(base.as_ref(), DriverPlace::Index { .. })
            && index.as_int() == Some(0)
        {
            source = base;
        }
        source
    }
}

#[non_exhaustive]
pub(super) struct DriverBoundsChecker<'a> {
    objects: &'a DriverObjectTable,
    design: &'a EirDesign,
    defaults: OnceCell<BTreeMap<&'a str, BTreeMap<EirGuardLabel, bool>>>,
}

impl<'a> DriverBoundsChecker<'a> {
    pub(super) fn new(design: &'a EirDesign, objects: &'a DriverObjectTable) -> Self {
        Self {
            objects,
            design,
            defaults: OnceCell::new(),
        }
    }

    // A missing choice is unresolved. Only a known opposite branch or
    // empty loop rules out a projection at the module's defaults.
    fn inactive_by_default(&self, module: &str, guard: &EirGuard) -> bool {
        if guard.is_root() {
            return false;
        }
        let defaults = self.defaults.get_or_init(|| {
            self.design
                .modules()
                .iter()
                .map(|m| (m.name(), instances::default_branches(m)))
                .collect()
        });
        let Some(choices) = defaults.get(module) else {
            return false;
        };
        guard.frames().iter().any(|frame| match frame {
            EirGuardFrame::IfThen { label } | EirGuardFrame::Loop { label, .. } => {
                choices.get(label) == Some(&false)
            }
            EirGuardFrame::IfElse { label } => choices.get(label) == Some(&true),
        })
    }

    pub(super) fn check_read(&self, read: &ReadFact) -> Result<(), CompileError> {
        self.check_place(
            read.module(),
            PlaceBounds::read(read, self.objects),
            read.origin(),
        )
    }

    pub(super) fn check_drive(&self, drive: &DriveFact) -> Result<(), CompileError> {
        self.check_place(
            drive.module(),
            PlaceBounds::write(drive, self.objects),
            drive.origin(),
        )
    }

    fn check_place(
        &self,
        module: &str,
        bounds: PlaceBounds<'_>,
        origin: &EirOrigin,
    ) -> Result<(), CompileError> {
        if bounds.is_within_bounds(|| self.inactive_by_default(module, bounds.guard)) {
            return Ok(());
        }
        Err(CompileError::driver_error(
            DriverError::DriverPlaceOutOfBounds {
                place: bounds.place.display(),
                root: bounds.root_name(),
            },
            origin.span(),
        ))
    }
}

#[non_exhaustive]
struct PlaceBounds<'a> {
    place: &'a DriverPlace,
    guard: &'a EirGuard,
    objects: &'a DriverObjectTable,
    access: Access,
    concrete_width: Option<u64>,
}

impl<'a> PlaceBounds<'a> {
    fn read(read: &'a ReadFact, objects: &'a DriverObjectTable) -> Self {
        Self {
            place: read.bounds_place(),
            guard: read.guard(),
            objects,
            access: Access::Read,
            concrete_width: None,
        }
    }

    fn write(drive: &'a DriveFact, objects: &'a DriverObjectTable) -> Self {
        Self {
            place: match drive.effect() {
                DriveEffect::Continuous => drive.target_place(),
                DriveEffect::Next { storage_target } => storage_target,
            },
            guard: drive.guard(),
            objects,
            access: Access::Write,
            concrete_width: None,
        }
    }

    fn is_within_bounds(&self, inactive_by_default: impl FnOnce() -> bool) -> bool {
        match self.range_for(self.place) {
            BoundsResult::Valid(_) => true,
            BoundsResult::Unknown => {
                if self.is_unprojected_place(self.place) || self.symbolic_projection_is_proven() {
                    return true;
                }
                use crate::eir::ProjectionWidth;
                // Only the root can grow at placement. An invalid projection
                // inside an element is invalid at every possible root width.
                match self.root_width().map(DriverBound::projection) {
                    Some(ProjectionWidth::Default(width)) => {
                        self.fits_width(width)
                            || (self.fits_width(u64::MAX) && inactive_by_default())
                    }
                    Some(ProjectionWidth::Required) => {
                        self.fits_width(u64::MAX) || self.is_symbolic_slice_projection(self.place)
                    }
                    Some(ProjectionWidth::Universal) | None => {
                        self.is_symbolic_slice_projection(self.place)
                    }
                }
            }
            BoundsResult::Invalid => false,
        }
    }

    fn root_width(&self) -> Option<&'a DriverBound> {
        let DriverPlace::Object(root) = self.root_place(self.place)? else {
            return None;
        };
        self.objects.width(root.id())
    }

    fn fits_width(&self, width: u64) -> bool {
        let concrete = Self {
            concrete_width: Some(width),
            ..*self
        };
        matches!(concrete.range_for(self.place), BoundsResult::Valid(_))
    }

    fn root_name(&self) -> String {
        self.root_place(self.place)
            .map(DriverPlace::display)
            .unwrap_or_else(|| self.place.display())
    }

    fn range_for(&self, place: &DriverPlace) -> BoundsResult {
        match place {
            DriverPlace::Object(object) => self.object_range(object.id()),
            DriverPlace::Expr(_) => BoundsResult::Unknown,
            DriverPlace::Slice { base, range } => {
                let base_range = self.range_for(base);
                let relative = range.static_range();
                self.apply_projection(base_range, relative)
            }
            DriverPlace::IndexedPartSelect { base, index, width } => {
                self.indexed_range(base, index, width.value())
            }
            DriverPlace::Index { base, index } => {
                if matches!(base.as_ref(), DriverPlace::Index { .. }) {
                    return BoundsResult::Unknown;
                }
                self.indexed_range(base, index, Some(1))
            }
        }
    }

    fn indexed_range(
        &self,
        base: &DriverPlace,
        index: &DriverExpr,
        width: Option<u64>,
    ) -> BoundsResult {
        let base_range = self.range_for(base);
        // Unrolling can leave a difference of literals as the entire read index.
        // Only fold it against a known declaration, outside instance width trials.
        // Subtracting recursive upper bounds would be unsound.
        let upper = if self.access == Access::Read
            && self.concrete_width.is_none()
            && matches!(base_range, BoundsResult::Valid(_))
            && let DriverExpr::Binary {
                op: crate::eir::EirBinaryOp::Sub,
                left,
                right,
            } = index
            && let (Some(a), Some(b)) = (left.as_int(), right.as_int())
        {
            a.checked_sub(b)
        } else {
            self.index_upper(base, index)
        };
        // Each subsequent selector sees only the width of that one element.
        let relative = upper.and_then(|i| DriverStaticRange::element_at(i, width?));
        self.apply_projection(base_range, relative)
    }

    fn index_upper(&self, base: &DriverPlace, index: &DriverExpr) -> Option<u64> {
        use crate::{driver::place::DriverExpr as D, eir::EirBinaryOp as B};
        match index {
            D::Int(n) => Some(*n),
            D::Zero => Some(0),
            D::Unary {
                op: crate::eir::EirUnaryOp::Unsigned,
                expr,
            } => self.index_upper(base, expr),
            D::Binary {
                op: B::Lt | B::LtEq | B::Gt | B::GtEq | B::Eq | B::NotEq,
                ..
            } => Some(1),
            // Replicating the sign cannot set a bit above the highest
            // possible input one. Keep all lower bits in the upper bound.
            D::Binary {
                op: B::AShr, left, ..
            } => {
                let value = match left.as_ref() {
                    D::Unary {
                        op: crate::eir::EirUnaryOp::Signed,
                        expr,
                    } => expr,
                    other => other,
                };
                let n = self.index_upper(base, value)?;
                Some(u64::MAX.checked_shr(n.leading_zeros()).unwrap_or(0))
            }
            D::Binary {
                op: B::Shr,
                left,
                right,
            } => {
                let n = self.index_upper(base, left)?;
                Some(
                    n.checked_shr(right.as_int().unwrap_or(0).min(64) as u32)
                        .unwrap_or(0),
                )
            }
            // Sign replication can set every bit, as can truncation and inversion.
            D::Call { name, args } if name == "$resize" && args.len() == 2 => {
                let w = args[0].as_int()?;
                let max = 1u64.checked_shl(w.try_into().ok()?)?.checked_sub(1)?;
                Some(self.index_upper(base, &args[1]).map_or(max, |n| n.min(max)))
            }
            D::Call { name, args } if name == "$part_select" && args.len() == 3 => 1u64
                .checked_shl(args[2].as_int()?.try_into().ok()?)?
                .checked_sub(1),
            D::Slice { range, .. } => 1u64
                .checked_shl(range.static_range()?.checked_width()?.try_into().ok()?)?
                .checked_sub(1),
            // Packed indexing yields a bit. An unpacked memory address
            // selects a word whose entire value can become the next index.
            D::Index { value, .. } => {
                let D::Ident(name) = value.as_ref() else {
                    return Some(1);
                };
                let DriverPlace::Object(obj) = self.root_place(base)? else {
                    return None;
                };
                let w = self.objects.indexed_width(obj.id(), name, self.guard)?;
                1u64.checked_shl(w.try_into().ok()?)?.checked_sub(1)
            }
            D::IndexedPartSelect { width, .. } => 1u64
                .checked_shl(width.value()?.try_into().ok()?)?
                .checked_sub(1),
            D::Ident(name) => {
                if let Some(n) = DriverLoopGuard::new(self.guard)
                    .named_loop(name)
                    .and_then(|(_, b)| b.upper_bound(name))
                {
                    return Some(n);
                }
                let DriverPlace::Object(obj) = self.root_place(base)? else {
                    return None;
                };
                let w = self.objects.sibling_width(obj.id(), name, self.guard)?;
                1u64.checked_shl(w.try_into().ok()?)?.checked_sub(1)
            }
            D::Binary {
                op: B::Add,
                left,
                right,
            } => self
                .index_upper(base, left)?
                .checked_add(self.index_upper(base, right)?),
            D::Binary {
                op: B::Mul,
                left,
                right,
            } => self
                .index_upper(base, left)?
                .checked_mul(self.index_upper(base, right)?),
            _ => None,
        }
    }

    fn object_range(&self, id: syl_hw::ObjectId) -> BoundsResult {
        let Some(width) = self
            .concrete_width
            .or_else(|| self.objects.width(id)?.value())
        else {
            return BoundsResult::Unknown;
        };
        if width == 0 {
            return BoundsResult::Invalid;
        }
        match width.checked_sub(1) {
            Some(high) => BoundsResult::Valid(DriverStaticRange::new(0, high)),
            None => BoundsResult::Invalid,
        }
    }

    fn apply_projection(
        &self,
        base: BoundsResult,
        relative: Option<DriverStaticRange>,
    ) -> BoundsResult {
        match (base, relative) {
            (BoundsResult::Invalid, _) => BoundsResult::Invalid,
            (BoundsResult::Valid(_), None) => BoundsResult::Invalid,
            (BoundsResult::Unknown, _) => BoundsResult::Unknown,
            (BoundsResult::Valid(base), Some(relative)) => {
                let Some(base_width) = base.checked_width() else {
                    return BoundsResult::Invalid;
                };
                if relative.high() >= base_width {
                    BoundsResult::Invalid
                } else {
                    BoundsResult::Valid(relative)
                }
            }
        }
    }

    fn is_unprojected_place(&self, place: &DriverPlace) -> bool {
        matches!(place, DriverPlace::Object(_) | DriverPlace::Expr(_))
    }

    fn is_symbolic_slice_projection(&self, place: &DriverPlace) -> bool {
        match place {
            DriverPlace::Slice { base, .. } => {
                self.is_unprojected_place(base) || self.is_symbolic_slice_projection(base)
            }
            DriverPlace::Object(_)
            | DriverPlace::IndexedPartSelect { .. }
            | DriverPlace::Index { .. }
            | DriverPlace::Expr(_) => false,
        }
    }

    fn root_place<'b>(&self, place: &'b DriverPlace) -> Option<&'b DriverPlace> {
        let mut current = place;
        loop {
            match current {
                DriverPlace::Slice { base, .. }
                | DriverPlace::IndexedPartSelect { base, .. }
                | DriverPlace::Index { base, .. } => current = base,
                DriverPlace::Object(_) => return Some(current),
                DriverPlace::Expr(_) => return None,
            }
        }
    }
}

#[derive(Clone, Copy)]
#[non_exhaustive]
enum BoundsResult {
    Valid(DriverStaticRange),
    Unknown,
    Invalid,
}

impl PlaceBounds<'_> {
    fn symbolic_projection_is_proven(&self) -> bool {
        if let Some(projection) = PackedProjection::resolve(self.place, self.objects) {
            return projection.within_bounds(self.guard, self.objects, self.access);
        }

        if let Some(element) = PackedElement::new(self.place)
            && let DriverPlace::Object(object) = element.base
            && let Some(total) = self.objects.width(object.id())
        {
            let (total, word) = match element
                .word
                .and_then(|width| self.objects.array_length(object.id(), width))
            {
                Some(length) => (length, None),
                None => (total, element.word),
            };
            if let Some(i) = element.index.constant_index() {
                if let Some(n) = word.and_then(|width| total.element_count(width)) {
                    return i < n;
                }
                let index = DriverBound::from_eir_expr(&EirExpr::Int(i));
                return total.fits_elements(&index, 1, word);
            }
            if let Some(bounds) = DriverLoopGuard::new(self.guard).single_loop_bounds()
                && let Some(offset) = bounds.offset(element.index)
            {
                return total.fits_elements(bounds.end(), offset, word);
            }
            if let Some((name, offset)) = element.index.index_with_offset()
                && self.objects.is_parameter(object.id(), name, self.guard)
                && let Some(after) = offset.checked_add(1)
            {
                let index = DriverBound::from_eir_expr(&EirExpr::ident(name));
                return total.fits_elements(&index, after, word);
            }
            return false;
        }
        let Some(loop_bounds) = DriverLoopGuard::new(self.guard).single_loop_bounds() else {
            return false;
        };
        SymbolicLoopProjection::new(self.place, loop_bounds, self.objects).is_in_bounds()
    }
}

#[non_exhaustive]
struct SymbolicLoopProjection<'a> {
    place: &'a DriverPlace,
    loop_bounds: DriverLoopBounds<'a>,
    objects: &'a DriverObjectTable,
}

impl<'a> SymbolicLoopProjection<'a> {
    fn new(
        place: &'a DriverPlace,
        loop_bounds: DriverLoopBounds<'a>,
        objects: &'a DriverObjectTable,
    ) -> Self {
        Self {
            place,
            loop_bounds,
            objects,
        }
    }

    fn is_in_bounds(&self) -> bool {
        match self.place {
            DriverPlace::Index { base, index } => {
                self.base_width(base)
                    .is_some_and(|width| self.loop_bounds.covers_bit_array(width))
                    && self.loop_bounds.index_matches(index)
            }
            DriverPlace::IndexedPartSelect { base, index, width } => {
                self.base_width(base)
                    .is_some_and(|base_width| self.loop_bounds.covers_part_array(base_width, width))
                    && self.loop_bounds.index_matches(index)
            }
            DriverPlace::Slice { base, .. } => {
                SymbolicLoopProjection::new(base, self.loop_bounds.clone(), self.objects)
                    .is_in_bounds()
            }
            DriverPlace::Object(_) | DriverPlace::Expr(_) => false,
        }
    }

    fn base_width(&self, place: &DriverPlace) -> Option<&DriverBound> {
        match place {
            DriverPlace::Object(object) => self.objects.width(object.id()),
            DriverPlace::Slice { base, .. }
            | DriverPlace::IndexedPartSelect { base, .. }
            | DriverPlace::Index { base, .. } => self.base_width(base),
            DriverPlace::Expr(_) => None,
        }
    }
}
