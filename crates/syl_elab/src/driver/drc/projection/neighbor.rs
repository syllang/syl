//! A read one lane away can escape a 0..N loop in only one iteration.
//! Prove that a containing static branch excludes that endpoint, using the
//! exact declared extent of this dimension and the active loop binding.
use super::DriverLoopGuard;
use crate::{
    driver::place::{DriverExpr, DriverObjectTable, LoopEndpoint},
    eir::{EirBinaryOp, EirExpr, EirGuard, EirGuardFrame},
};
use syl_hw::ObjectId;

pub(super) fn within_bounds(
    root: ObjectId,
    index: &DriverExpr,
    extent: &str,
    guard: &EirGuard,
    objects: &DriverObjectTable,
) -> bool {
    let (name, point) = match index {
        DriverExpr::Binary {
            op: EirBinaryOp::Sub,
            left,
            right,
        } if right.as_int() == Some(1) => {
            let DriverExpr::Ident(name) = left.as_ref() else {
                return false;
            };
            (name.as_str(), LoopEndpoint::First)
        }
        _ => {
            let Some((name, 1)) = index.index_with_offset() else {
                return false;
            };
            (name, LoopEndpoint::Last { end: extent })
        }
    };

    let loops = DriverLoopGuard::new(guard);
    let Some(pos) = loops.loop_position(name) else {
        return false;
    };
    let frames = guard.frames();
    let EirGuardFrame::Loop { start, end, .. } = &frames[pos] else {
        return false;
    };
    if !matches!(start.expr(), EirExpr::Int(0) | EirExpr::Zero)
        || !matches!(end.expr(), EirExpr::Ident(n) if n == extent)
        || loops.loop_position(extent).is_some()
        || !objects.is_parameter(root, extent, guard)
        || objects.sibling_id(root, name, guard).is_some()
    {
        return false;
    }
    // Conditions above this loop may refer to an outer, shadowed index.
    frames[pos + 1..].iter().any(|frame| {
        let (label, selected) = match frame {
            EirGuardFrame::IfThen { label } => (label, true),
            EirGuardFrame::IfElse { label } => (label, false),
            EirGuardFrame::Loop { .. } => return false,
        };
        objects
            .choice(root, label)
            .and_then(|choice| choice.at_loop_endpoint(name, point))
            .is_some_and(|value| value != selected)
    })
}
