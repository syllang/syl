use crate::{
    CompileError, DriverError,
    driver::{
        DriveEffect, DriveFact,
        place::{DriverExpr, DriverObjectTable, DriverPlace},
    },
    eir::{EirDesign, EirDirection, EirGuard, EirGuardFrame},
};

// Each selectable lane creates a separate driver in synthesis. Bound the
// product of the dynamic dimensions, leaving fixed slices and pins alone.
const MAX_LANES: u64 = 4096;

pub(super) fn check_decode(
    design: &EirDesign,
    objects: &DriverObjectTable,
    drive: &DriveFact,
) -> Option<CompileError> {
    if !matches!(drive.effect(), DriveEffect::Continuous)
        || matches!(drive.target_place(), DriverPlace::Object(_))
    {
        return None;
    }
    let (name, _, lanes) = projection(drive.target_place(), objects, drive.guard())?;
    if lanes <= MAX_LANES {
        return None;
    }
    let module = design
        .modules()
        .iter()
        .find(|m| m.name() == drive.module())?;
    module
        .ports()
        .iter()
        .any(|p| p.name() == name && p.direction() == EirDirection::InOut)
        .then(|| {
            CompileError::driver_error(
                DriverError::InoutDecodeLimit {
                    name: name.into(),
                    lanes,
                    limit: MAX_LANES,
                },
                drive.origin().span(),
            )
        })
}

fn projection<'a>(
    place: &'a DriverPlace,
    objects: &DriverObjectTable,
    guard: &EirGuard,
) -> Option<(&'a str, u64, u64)> {
    let (base, index, width) = match place {
        DriverPlace::Object(root) => {
            return Some((root.name(), objects.width(root.id())?.value()?, 1));
        }
        DriverPlace::Slice { base, range } => {
            let (name, _, lanes) = projection(base, objects, guard)?;
            return Some((name, range.static_range()?.checked_width()?, lanes));
        }
        DriverPlace::Index { base, index } => (base, index, 1),
        DriverPlace::IndexedPartSelect { base, index, width } => (base, index, width.value()?),
        DriverPlace::Expr(_) => return None,
    };
    let (name, parent, mut lanes) = projection(base, objects, guard)?;
    let fixed = matches!(
        index,
        DriverExpr::Int(_) | DriverExpr::Bool(_) | DriverExpr::Zero
    ) || matches!(index, DriverExpr::Ident(n) if guard.frames().iter().any(
            |frame| matches!(frame, EirGuardFrame::Loop { index, .. } if index == n)));
    if !fixed {
        lanes = lanes.saturating_mul(parent.checked_div(width)?);
    }
    Some((name, width, lanes))
}
