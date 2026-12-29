//! Shared reference simulation order. Drives precede the pulse; waveform
//! and model observers see every settled phase before any output checks.
use std::borrow::Cow;
use syl_sim::{
    ClockEvent, DomainId, HwDirection, RuntimeError, SignalId, SimPort, Simulator, Value,
};

pub(super) struct Pulse {
    rising: Vec<ClockEvent>,
    falling: Vec<ClockEvent>,
}

impl Pulse {
    pub(super) fn new(clocks: &[DomainId]) -> Self {
        Self {
            rising: clocks.iter().copied().map(ClockEvent::Rising).collect(),
            falling: clocks.iter().copied().map(ClockEvent::Falling).collect(),
        }
    }

    pub(super) fn run<E>(
        &self,
        sim: &mut Simulator,
        failure: impl Fn(RuntimeError, &'static str) -> E,
        mut sample: impl FnMut(&Simulator, &'static str) -> Result<(), E>,
    ) -> Result<(), E> {
        sim.eval_comb().map_err(|e| failure(e, "drive"))?;
        sample(sim, "drive")?;
        if !self.rising.is_empty() {
            for (phase, events) in [("rising", &self.rising), ("falling", &self.falling)] {
                sim.step_clocks(events).map_err(|e| failure(e, phase))?;
                sample(sim, phase)?;
            }
        }
        Ok(())
    }
}

pub(super) struct SignalValue {
    pub signal: SignalId,
    pub name: String,
    pub value: Value,
}

pub(super) enum SampleError<'a> {
    Mismatch {
        signal: SignalId,
        name: &'a str,
        expected: Value,
    },
    UnknownOutput(&'a SimPort),
}

/// Check explicit expectations first. Earlier iterations of a live repeat
/// supply no expectations but still enforce the selected unknown-output rule.
pub(super) fn check_sample<'a>(
    sim: &'a Simulator,
    expect: &'a [SignalValue],
    fail_on_x: bool,
) -> Result<(), SampleError<'a>> {
    for binding in expect {
        // Offline traces retain compact literals until the sample is taken.
        let width = sim.design().signal(binding.signal).width;
        let expected = if binding.value.width() == width {
            Cow::Borrowed(&binding.value)
        } else {
            Cow::Owned(binding.value.resized(width))
        };
        if sim.read(binding.signal) != expected.as_ref() {
            return Err(SampleError::Mismatch {
                name: &binding.name,
                signal: binding.signal,
                expected: expected.into_owned(),
            });
        }
    }
    if fail_on_x
        && let Some(port) = sim
            .design()
            .top_ports()
            .iter()
            .find(|p| p.direction != HwDirection::In && !sim.read(p.signal).is_known())
    {
        return Err(SampleError::UnknownOutput(port));
    }
    Ok(())
}
