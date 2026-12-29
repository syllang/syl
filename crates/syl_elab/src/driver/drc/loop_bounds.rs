use crate::{
    driver::{
        DriveFact,
        place::{DriverBound, DriverExpr, DriverPlace},
    },
    eir::{EirBound, EirGuard, EirGuardFrame},
};

#[non_exhaustive]
pub(super) struct DriverLoopGuard<'a> {
    guard: &'a EirGuard,
}

impl<'a> DriverLoopGuard<'a> {
    pub(super) fn new(guard: &'a EirGuard) -> Self {
        Self { guard }
    }

    /// The innermost binding shadows any outer loop of the same name.
    pub(super) fn loop_position(&self, name: &str) -> Option<usize> {
        self.guard
            .frames()
            .iter()
            .rposition(|frame| matches!(frame, EirGuardFrame::Loop { index, .. } if index == name))
    }

    pub(super) fn named_loop(&self, name: &str) -> Option<(usize, DriverLoopBounds<'a>)> {
        let pos = self.loop_position(name)?;
        let EirGuardFrame::Loop {
            index, start, end, ..
        } = &self.guard.frames()[pos]
        else {
            return None;
        };
        Some((pos, DriverLoopBounds::new(index, start, end)))
    }

    pub(super) fn single_loop_bounds(&self) -> Option<DriverLoopBounds<'a>> {
        self.single_loop_after(&EirGuard::root())
            .map(DriverLoopContext::into_bounds)
    }

    /// Each iteration of a loop enclosing a declaration creates a separate
    /// object. Only a loop inside that scope can fill the object's lanes.
    pub(super) fn single_loop_after(&self, scope: &EirGuard) -> Option<DriverLoopContext<'a>> {
        let inner = self.guard.frames().strip_prefix(scope.frames())?;
        let mut loop_frame = None;
        let mut residual = scope.frames().to_vec();
        for frame in inner {
            if matches!(frame, EirGuardFrame::Loop { .. }) {
                if loop_frame.replace(frame).is_some() {
                    return None;
                }
            } else {
                residual.push(frame.clone());
            }
        }
        let Some(EirGuardFrame::Loop {
            index, start, end, ..
        }) = loop_frame
        else {
            return None;
        };
        Some(DriverLoopContext::new(
            DriverLoopBounds::new(index, start, end),
            EirGuard::from_frames(&residual),
        ))
    }
}

#[non_exhaustive]
pub(super) struct DriverLoopContext<'a> {
    bounds: DriverLoopBounds<'a>,
    residual: EirGuard,
}

impl<'a> DriverLoopContext<'a> {
    fn new(bounds: DriverLoopBounds<'a>, residual: EirGuard) -> Self {
        Self { bounds, residual }
    }

    pub(super) fn bounds(&self) -> &DriverLoopBounds<'a> {
        &self.bounds
    }

    pub(super) fn into_bounds(self) -> DriverLoopBounds<'a> {
        self.bounds
    }

    pub(super) fn into_residual_guard(self) -> EirGuard {
        self.residual
    }
}

#[derive(Clone)]
#[non_exhaustive]
pub(super) struct DriverLoopBounds<'a> {
    loop_index: &'a str,
    start: DriverBound,
    end: DriverBound,
}

impl<'a> DriverLoopBounds<'a> {
    fn new(loop_index: &'a str, start: &EirBound, end: &EirBound) -> Self {
        Self {
            loop_index,
            start: DriverBound::from_eir_bound(start),
            end: DriverBound::from_eir_bound(end),
        }
    }

    pub(super) fn upper_bound(&self, name: &str) -> Option<u64> {
        if self.loop_index != name || !self.starts_at_zero() {
            return None;
        }
        self.end.value()?.checked_sub(1)
    }

    pub(super) fn offset(&self, index: &DriverExpr) -> Option<u64> {
        let (name, offset) = index.index_with_offset()?;
        (self.starts_at_zero() && name == self.loop_index).then_some(offset)
    }

    pub(super) fn end(&self) -> &DriverBound {
        &self.end
    }

    pub(super) fn index_matches(&self, index: &DriverExpr) -> bool {
        self.starts_at_zero() && matches!(index, DriverExpr::Ident(name) if name == self.loop_index)
    }

    pub(super) fn covers_bit_array(&self, width: &DriverBound) -> bool {
        self.starts_at_zero() && width.has_same_formula(&self.end)
    }

    pub(super) fn covers_part_array(&self, width: &DriverBound, part_width: &DriverBound) -> bool {
        self.starts_at_zero() && width.has_product_formula(&self.end, part_width)
    }

    fn starts_at_zero(&self) -> bool {
        self.start.value() == Some(0)
    }
}

/// One direct packed projection. A narrow field or a nested projection
/// needs its own bounds proof and cannot stand for the entire root.
#[non_exhaustive]
pub(super) struct PackedElement<'a> {
    pub(super) base: &'a DriverPlace,
    pub(super) index: &'a DriverExpr,
    pub(super) word: Option<&'a DriverBound>,
}

impl<'a> PackedElement<'a> {
    pub(super) fn new(place: &'a DriverPlace) -> Option<Self> {
        let (base, index, word) = match place {
            DriverPlace::Index { base, index } => (base, index, None),
            DriverPlace::IndexedPartSelect { base, index, width } => (base, index, Some(width)),
            _ => return None,
        };
        matches!(base.as_ref(), DriverPlace::Object(_)).then_some(Self { base, index, word })
    }
}

/// A zero-based loop writing i+k cannot reach a fixed lane below k.
/// Never compare offsets of two loops directly. Different iterations
/// can still write the same lane.
pub(super) fn separated_by_loop(left: &DriveFact, right: &DriveFact) -> bool {
    let (Some(a), Some(b)) = (
        PackedElement::new(left.target_place()),
        PackedElement::new(right.target_place()),
    ) else {
        return false;
    };
    if a.word != b.word {
        return false;
    }
    let (prefix, variable, guard) = match (a.index.constant_index(), b.index.constant_index()) {
        (Some(i), None) => (i, b.index, right.guard()),
        (None, Some(i)) => (i, a.index, left.guard()),
        _ => return false,
    };
    DriverLoopGuard::new(guard)
        .single_loop_bounds()
        .and_then(|bounds| bounds.offset(variable))
        .is_some_and(|offset| prefix < offset)
}

#[cfg(test)]
mod tests;
