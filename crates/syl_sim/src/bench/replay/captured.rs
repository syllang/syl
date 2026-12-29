//! Validate even the suffix beyond the first failing assertion before
//! evaluating an imported capture or starting its waveform.
use super::{Player, ReplayFailure, Result, StimulusStep, invalid};
use crate::{
    HwDirection, SimDesign, Value,
    bench::{compile, run},
    runtime::clock_sources,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::Write,
};

pub(in crate::bench) fn captured(
    design: &SimDesign,
    steps: &[StimulusStep],
    out: Option<&mut dyn Write>,
) -> Result<Option<ReplayFailure>> {
    compile::validate_design(design)?;
    let first = steps.first().ok_or_else(|| invalid("empty capture"))?;
    let sources: BTreeSet<_> = clock_sources(design).into_iter().collect();
    let ports: BTreeMap<_, _> = design
        .top_ports()
        .iter()
        .map(|p| (p.name.as_str(), p))
        .collect();
    let mut clocks = BTreeMap::new();
    for (&name, port) in &ports {
        if port.direction == HwDirection::In {
            if sources.contains(&port.signal) {
                clocks.insert(name, port.signal);
            } else if !first.drive.contains_key(name) {
                return Err(invalid(format!("missing initial drive of {name}")));
            }
        }
    }
    // Captured plans already charge at least these costs to their replay
    // budget. Check again for external inputs, including empty idle steps.
    let mut remaining = 64 * 1024 * 1024usize;
    let mut charge = |bytes: usize| -> Result<()> {
        remaining = remaining
            .checked_sub(bytes)
            .ok_or_else(|| invalid("capture exceeds 64 MiB budget"))?;
        Ok(())
    };
    for (index, step) in steps.iter().enumerate() {
        charge(128)?;
        let mut pulsed = BTreeSet::new();
        for name in &step.clocks {
            charge(64 + name.len())?;
            if !clocks.contains_key(name.as_str()) || !pulsed.insert(name) {
                return Err(invalid(format!(
                    "step {index}: invalid or repeated clock {name}"
                )));
            }
        }
        for (driving, pins) in [(true, &step.drive), (false, &step.expect)] {
            for (name, bits) in pins {
                charge(640 + name.len() + bits.len())?;
                let port = ports
                    .get(name.as_str())
                    .ok_or_else(|| invalid(format!("step {index}: unknown port {name}")))?;
                if clocks.contains_key(name.as_str())
                    || (driving && port.direction == HwDirection::Out)
                    || (!driving && port.direction == HwDirection::In)
                {
                    return Err(invalid(format!("step {index}: wrong direction for {name}")));
                }
                let width = design.signal(port.signal).width;
                if bits.len() != width as usize
                    || !bits.bytes().all(|b| matches!(b, b'0' | b'1' | b'x' | b'z'))
                {
                    return Err(invalid(format!(
                        "step {index}: expected {width} bits over 01xz for {name}"
                    )));
                }
            }
        }
    }
    let mut sim = run::simulator(design);
    for signal in clocks.values() {
        sim.drive(*signal, Value::zero(1)).map_err(invalid)?;
    }
    Player::play(sim, steps.iter(), out)
}
