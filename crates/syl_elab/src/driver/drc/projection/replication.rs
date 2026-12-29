//! Opposite arms exclude one another only for the same decision. A
//! replicated condition can be true for one writer and false for another
//! writer of the very same destination bit.
use super::{DriverLoopGuard, selectors};
use crate::{
    driver::{
        DriveEffect, DriveFact,
        place::{DriverObjectTable, DriverPlace},
    },
    eir::{EirGuard, EirGuardFrame},
};

pub(super) fn same_decision(
    left: &DriveFact,
    right: &DriveFact,
    position: usize,
    objects: &DriverObjectTable,
) -> bool {
    let (Some((root, a)), Some((other, b))) =
        (selectors(destination(left)), selectors(destination(right)))
    else {
        return false;
    };
    let Some(depth) = objects.declaration_depth(root) else {
        return false;
    };
    if root != other || depth > position {
        return false;
    }
    let frames = left.guard().frames();
    let label = match &frames[position] {
        EirGuardFrame::IfThen { label } | EirGuardFrame::IfElse { label } => label,
        EirGuardFrame::Loop { .. } => return false,
    };
    // The common prefix ends at the opposite branch. Loops outside the
    // declaration choose independent objects. Inner loops must either leave
    // the condition invariant or agree on the iteration at any aliased bit.
    for (pos, frame) in frames[..position].iter().enumerate().skip(depth) {
        let EirGuardFrame::Loop { index, .. } = frame else {
            continue;
        };
        if objects.may_depend_on(root, label, index)
            && !(binds(left.guard(), pos, index)
                && binds(right.guard(), pos, index)
                && same_lane(&a, &b, index))
        {
            return false;
        }
    }
    true
}

fn destination(drive: &DriveFact) -> &DriverPlace {
    match drive.effect() {
        DriveEffect::Next { storage_target } => storage_target,
        DriveEffect::Continuous => drive.target_place(),
    }
}

fn binds(guard: &EirGuard, pos: usize, index: &str) -> bool {
    DriverLoopGuard::new(guard)
        .named_loop(index)
        .is_some_and(|(binding, _)| binding == pos)
}

/// Compare from the root. A matching lane stride enforces equal element
/// numbers at an overlapping bit. Equal offsets on the same induction
/// variable then force the writers to come from the same iteration.
fn same_lane(left: &[&DriverPlace], right: &[&DriverPlace], name: &str) -> bool {
    use DriverPlace::{Index, IndexedPartSelect, Slice};
    for (a, b) in left.iter().rev().zip(right.iter().rev()) {
        let (x, y) = match (a, b) {
            (Slice { range: x, .. }, Slice { range: y, .. })
                if x.low().has_same_formula(y.low()) && x.high().has_same_formula(y.high()) =>
            {
                continue;
            }
            (Index { index: x, .. }, Index { index: y, .. }) => (x, y),
            (
                IndexedPartSelect {
                    index: x,
                    width: wx,
                    ..
                },
                IndexedPartSelect {
                    index: y,
                    width: wy,
                    ..
                },
            ) if wx.has_same_formula(wy) => (x, y),
            _ => return false,
        };
        if let Some((bound, offset)) = x.index_with_offset()
            && bound == name
            && y.index_with_offset() == Some((name, offset))
        {
            return true;
        }
    }
    false
}
