use crate::{
    CompileError, DriverError,
    driver::{
        DriveEffect, DriveFact, DriverFacts,
        place::{DriverExpr, DriverObject, DriverObjectTable, DriverPlace, DriverPlaceResolver},
    },
    eir::{EirDesign, EirDirection, EirExpr, EirGuard, EirGuardFrame, EirPlace, EirUnaryOp},
};

use std::collections::{BTreeMap, BTreeSet};
use syl_hw::ObjectId;

// Each selectable lane creates a separate driver in synthesis. Bound the
// product of the dynamic dimensions, leaving fixed slices and pins alone.
const MAX_LANES: u64 = 4096;

pub(super) struct Decoders<'a> {
    facts: &'a DriverFacts,
    pins: BTreeSet<ObjectId>,
    sources: Option<BTreeMap<ObjectId, Vec<&'a DriveFact>>>,
}

impl<'a> Decoders<'a> {
    pub(super) fn new(design: &EirDesign, facts: &'a DriverFacts) -> Self {
        let mut pins = BTreeSet::new();
        for module in design.modules() {
            for port in module.ports() {
                if port.direction() == EirDirection::InOut
                    && let Some(id) =
                        facts
                            .objects()
                            .object_id(module.name(), port.name(), &EirGuard::root())
                {
                    pins.insert(id);
                }
            }
        }
        Self {
            facts,
            pins,
            sources: None,
        }
    }

    pub(super) fn check(&mut self, drive: &'a DriveFact) -> Option<CompileError> {
        if self.pins.is_empty()
            || !matches!(drive.effect(), DriveEffect::Continuous)
            || matches!(drive.target_place(), DriverPlace::Object(_))
        {
            return None;
        }
        let (root, _, lanes) =
            projection(drive.target_place(), self.facts.objects(), drive.guard())?;
        if lanes <= 1 || !self.pins.contains(&root.id()) {
            return None;
        }
        if lanes > MAX_LANES {
            return Some(CompileError::driver_error(
                DriverError::InoutDecodeLimit {
                    name: root.name().into(),
                    lanes,
                    limit: MAX_LANES,
                },
                drive.origin().span(),
            ));
        }
        let hidden = self.hidden_enable(drive)?;
        let related = if hidden.origin().span() == drive.origin().span() {
            vec![]
        } else {
            vec![(hidden.origin().span(), "high-impedance driver here".into())]
        };
        Some(CompileError::driver_error_with_related(
            DriverError::HiddenInoutEnable {
                name: root.name().into(),
            },
            drive.origin().span(),
            related,
        ))
    }

    // A synthesized internal wire carries bits, with no separate output
    // enable. Trace only aliases and data branches, stopping at physical pins,
    // registers and ordinary logic. Build the index only for dynamic drives.
    fn hidden_enable(&mut self, drive: &'a DriveFact) -> Option<&'a DriveFact> {
        let sources = self.sources.get_or_insert_with(|| {
            let mut sources = BTreeMap::<ObjectId, Vec<_>>::new();
            for d in self.facts.drives() {
                let mut place = d.target_place();
                while let DriverPlace::Slice { base, .. }
                | DriverPlace::Index { base, .. }
                | DriverPlace::IndexedPartSelect { base, .. } = place
                {
                    place = base;
                }
                if let DriverPlace::Object(o) = place
                    && !self.pins.contains(&o.id())
                {
                    sources.entry(o.id()).or_default().push(d);
                }
            }
            sources
        });
        let objects = self.facts.objects();
        let mut pending = vec![Trace {
            context: None,
            driver: drive,
            actual: None,
        }];
        let mut seen = BTreeSet::new();
        let mut outputs = BTreeMap::<ObjectId, OutputLinks>::new();
        while let Some(step) = pending.pop() {
            let Trace {
                context,
                driver,
                actual,
            } = step;
            if actual.is_none()
                && let Some(port) = &driver.output_source
            {
                let Some(output) = objects.object_id(&port.module, &port.formal, &EirGuard::root())
                else {
                    continue;
                };
                // Summarize a formal output only once. Both newly discovered
                // input aliases and new callers must follow the corresponding
                // actual, even in a shared or recursively generated module.
                let links = outputs.entry(output).or_default();
                if links.callers.is_empty()
                    && let Some(drivers) = sources.get(&output)
                {
                    pending.extend(drivers.iter().map(|driver| Trace {
                        context: Some(output),
                        driver,
                        actual: None,
                    }));
                }
                pending.extend(links.inputs.iter().filter_map(|name| step.binding(name)));
                links.callers.push(step);
                continue;
            }
            let mut aliases = Vec::new();
            let direct = actual.is_none() && std::ptr::eq(driver, drive);
            if actual
                .or_else(|| driver.value())
                .is_some_and(|v| concealed(v, direct, &mut aliases))
            {
                return Some(driver);
            }
            let resolver = DriverPlaceResolver::new(driver.module(), driver.guard(), objects);
            for alias in aliases {
                let name = alias.root_name();
                let Some(id) = objects.object_id(driver.module(), name, driver.guard()) else {
                    continue;
                };
                let Some(inputs) = sources.get(&id) else {
                    if !self.pins.contains(&id)
                        && let Some(links) = context.and_then(|id| outputs.get_mut(&id))
                        && links.inputs.insert(name.to_owned())
                    {
                        pending.extend(links.callers.iter().filter_map(|c| c.binding(name)));
                    }
                    continue;
                };
                let selected = resolver.resolve_place(&alias).ok();
                if !seen.insert((context, id, selected.clone())) {
                    continue;
                }
                for &src in inputs {
                    if selected
                        .as_ref()
                        .is_some_and(|p| !p.overlaps(src.target_place()))
                    {
                        continue;
                    }
                    if src.module() != drive.module()
                        || !super::guard::DriverGuardSet::new(src.guard(), drive.guard())
                            .is_mutually_exclusive()
                    {
                        pending.push(Trace {
                            context,
                            driver: src,
                            actual: None,
                        });
                    }
                }
            }
        }
        None
    }
}

#[derive(Default)]
struct OutputLinks<'a> {
    callers: Vec<Trace<'a>>,
    inputs: BTreeSet<String>,
}

#[derive(Clone, Copy)]
struct Trace<'a> {
    context: Option<ObjectId>,
    driver: &'a DriveFact,
    actual: Option<&'a EirExpr>,
}

impl<'a> Trace<'a> {
    fn binding(self, name: &str) -> Option<Self> {
        let connection = self
            .driver
            .output_source
            .as_ref()?
            .bindings
            .iter()
            .find(|c| c.formal() == name)?;
        Some(Self {
            actual: Some(connection.actual()),
            ..self
        })
    }
}

fn concealed(value: &EirExpr, direct: bool, aliases: &mut Vec<EirPlace>) -> bool {
    use EirExpr::*;
    if let Ok(place) = EirPlace::try_from(value) {
        aliases.push(place);
        return false;
    }
    match value {
        HighZ => !direct,
        Mux {
            then_value,
            else_value,
            ..
        } => concealed(then_value, direct, aliases) || concealed(else_value, direct, aliases),
        Select { arms, default, .. } => {
            arms.iter()
                .any(|arm| concealed(arm.value(), direct, aliases))
                || concealed(default, direct, aliases)
        }
        Call { name, args } if name == "$resize" && args.len() == 2 => {
            concealed(&args[1], direct, aliases)
        }
        Call { name, args } if name == "$part_select" && args.len() == 3 => {
            concealed(&args[0], false, aliases)
        }
        Unary {
            op: EirUnaryOp::Unsigned | EirUnaryOp::Signed,
            expr,
        } => concealed(expr, false, aliases),
        Index { value, .. } | IndexedPartSelect { value, .. } | Slice { value, .. } => {
            concealed(value, false, aliases)
        }
        Concat(parts) => parts.iter().any(|part| concealed(part, false, aliases)),
        _ => false,
    }
}

fn projection<'a>(
    place: &'a DriverPlace,
    objects: &DriverObjectTable,
    guard: &EirGuard,
) -> Option<(&'a DriverObject, u64, u64)> {
    let (base, index, width) = match place {
        DriverPlace::Object(root) => {
            return Some((root, objects.width(root.id())?.value()?, 1));
        }
        DriverPlace::Slice { base, range } => {
            let (root, _, lanes) = projection(base, objects, guard)?;
            return Some((root, range.static_range()?.checked_width()?, lanes));
        }
        DriverPlace::Index { base, index } => (base, index, 1),
        DriverPlace::IndexedPartSelect { base, index, width } => (base, index, width.value()?),
        DriverPlace::Expr(_) => return None,
    };
    let (root, parent, mut lanes) = projection(base, objects, guard)?;
    let fixed = matches!(
        index,
        DriverExpr::Int(_) | DriverExpr::Bool(_) | DriverExpr::Zero
    ) || matches!(index, DriverExpr::Ident(n) if guard.frames().iter().any(
            |frame| matches!(frame, EirGuardFrame::Loop { index, .. } if index == n)));
    if !fixed {
        lanes = lanes.saturating_mul(parent.checked_div(width)?);
    }
    Some((root, width, lanes))
}
