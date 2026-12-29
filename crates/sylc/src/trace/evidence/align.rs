//! Only the setup sample is comparable on an aborted assertion edge. The simulator
//! checks assertions before register updates. An external simulator may still
//! commit that edge, so treating its settled values as pre-update is unsound.
use super::{
    super::{Budget, Edge, Result, TraceArgs, error},
    event::Failure,
    stream::Side,
};
use serde::Serialize;
use std::collections::BTreeSet;
use syl_sim::{HwDirection, HwResetMode, HwResetPolarity, SimDesign};

pub(super) struct Selection {
    pub inputs: BTreeSet<String>,
    pub observed: BTreeSet<String>,
    pub clock: String,
    reset: Option<(String, bool)>,
}

impl Selection {
    pub fn new(design: &SimDesign, args: &TraceArgs) -> Result<Self> {
        if !design.externs.is_empty() {
            return Err(error("evidence does not execute or verify external models"));
        }
        let [domain] = design.clocks.as_slice() else {
            return Err(error("evidence requires a single top-level clock"));
        };
        let path = |id| design.signal(id).source.path.clone();
        let clock = path(domain.signal);
        let mut inputs = BTreeSet::new();
        let mut observed: BTreeSet<_> = args.signals.iter().cloned().collect();
        for pin in design.top_ports() {
            match pin.direction {
                HwDirection::In => {
                    inputs.insert(path(pin.signal));
                }
                HwDirection::Out if args.signals.is_empty() => {
                    observed.insert(path(pin.signal));
                }
                HwDirection::Out => {}
                HwDirection::InOut => return Err(error("evidence cannot verify inout drives")),
                _ => return Err(error("unsupported port direction for trace evidence")),
            }
        }
        observed.retain(|name| !inputs.contains(name));
        if observed.is_empty() {
            return Err(error(
                "select at least one output or internal signal for evidence",
            ));
        }
        if args.edge == Some(Edge::Falling)
            || args.clock.as_ref() != Some(&clock)
            || !inputs.remove(&clock)
        {
            return Err(error(format!(
                "evidence requires the rising edge of top input {clock}"
            )));
        }
        let reset = match design.resets.as_slice() {
            [] => None,
            [r] if r.mode == HwResetMode::Sync && inputs.contains(&path(r.signal)) => {
                Some((path(r.signal), r.polarity == HwResetPolarity::ActiveHigh))
            }
            _ => return Err(error("evidence supports at most one synchronous top reset")),
        };
        Ok(Self {
            inputs,
            observed,
            clock,
            reset,
        })
    }

    pub fn options(&self, args: &TraceArgs) -> TraceArgs {
        TraceArgs {
            signals: self.inputs.iter().chain(&self.observed).cloned().collect(),
            ..args.clone()
        }
    }

    fn resetting(&self, native: &Side<'_>) -> Result<bool> {
        let Some((path, high)) = &self.reset else {
            return Ok(false);
        };
        Ok(native.value(path)?.as_u64() == Some(u64::from(*high)))
    }
}

#[derive(Clone, Copy, Serialize)]
pub(super) enum Phase {
    #[serde(rename = "before_rising")]
    Setup,
    #[serde(rename = "at_rising")]
    Input,
    #[serde(rename = "after_rising")]
    PostUpdate,
    #[serde(rename = "after_falling")]
    Expectation,
}

impl Phase {
    pub fn description(self) -> &'static str {
        match self {
            Self::Setup => "before rising",
            Self::Input => "at rising",
            Self::PostUpdate => "after rising",
            Self::Expectation => "after falling",
        }
    }
}

#[derive(Serialize)]
pub(super) struct Pair {
    pub path: String,
    pub cycle: u64,
    pub phase: Phase,
    pub native_tick: String,
    pub peer_tick: String,
    pub native_value: String,
    pub peer_value: String,
}

#[derive(Default, Serialize)]
pub(super) struct Comparison {
    pub before_rising: u64,
    pub after_rising: u64,
    pub after_falling: u64,
    pub known_pairs: u64,
    pub initial_x: Vec<String>,
    pub first_input_conflict: Option<Pair>,
    pub first_difference: Option<Pair>,
    pub first_unknown: Option<Pair>,
}

struct Sample<'a, 'b> {
    native: &'a Side<'b>,
    peer: &'a Side<'b>,
    cycle: u64,
    phase: Phase,
}

impl Sample<'_, '_> {
    fn pair(&self, path: &str, budget: &mut Budget) -> Result<Pair> {
        // The same wide port can appear in multiple retained events (for
        // example an initial X and a later known difference).
        budget.signal(self.native.width(path))?;
        budget.signal(self.peer.width(path))?;
        Ok(Pair {
            path: path.into(),
            cycle: self.cycle,
            phase: self.phase,
            native_tick: self.native.time().to_string(),
            peer_tick: self.peer.time().to_string(),
            native_value: self.native.value(path)?.to_binary(),
            peer_value: self.peer.value(path)?.to_binary(),
        })
    }

    fn check(
        &self,
        selection: &Selection,
        comparison: &mut Comparison,
        budget: &mut Budget,
    ) -> Result<()> {
        // Never attribute later output differences to the design after a
        // stimulus discrepancy. Keep reading both files to validate the prefix.
        if comparison.first_input_conflict.is_some() {
            return Ok(());
        }
        for path in &selection.inputs {
            let left = self.native.value(path)?;
            if !left.is_known() || left != self.peer.value(path)? {
                comparison.first_input_conflict = Some(self.pair(path, budget)?);
                return Ok(());
            }
        }
        match self.phase {
            Phase::Setup => comparison.before_rising += 1,
            Phase::PostUpdate => comparison.after_rising += 1,
            Phase::Expectation => comparison.after_falling += 1,
            Phase::Input => return Ok(()),
        }
        for path in &selection.observed {
            let left = self.native.value(path)?;
            let right = self.peer.value(path)?;
            if left.is_known() && right.is_known() {
                comparison.known_pairs += 1;
                if left != right && comparison.first_difference.is_none() {
                    comparison.first_difference = Some(self.pair(path, budget)?);
                }
            } else if self.cycle == 1
                && matches!(self.phase, Phase::Setup)
                && left == right
                && !left.has_z()
                && selection.resetting(self.native)?
            {
                comparison.initial_x.push(path.clone());
            } else if comparison.first_unknown.is_none() {
                comparison.first_unknown = Some(self.pair(path, budget)?);
            }
        }
        Ok(())
    }
}

pub(super) fn compare<'a>(
    native: &mut Side<'a>,
    peer: &mut Side<'a>,
    selection: &Selection,
    failure: &Failure,
    budget: &mut Budget,
) -> Result<Comparison> {
    let mut result = Comparison::default();
    let cycles = failure.cycle();
    let aborted = failure.expected_port().is_none();
    for cycle in 1..=cycles {
        let rise = native.rise(cycle)?;
        let other = peer.rise(cycle)?;
        Sample {
            native,
            peer,
            cycle,
            phase: Phase::Setup,
        }
        .check(selection, &mut result, budget)?;
        native.apply(rise);
        peer.apply(other);
        // Check settled input values again to reject same-tick data changes,
        // including on the failing edge where no post-update sample exists.
        let phase = if cycle == cycles && aborted {
            Phase::Input
        } else {
            Phase::PostUpdate
        };
        Sample {
            native,
            peer,
            cycle,
            phase,
        }
        .check(selection, &mut result, budget)?;
    }
    if !aborted {
        native.final_fall()?;
        peer.final_fall()?;
        Sample {
            native,
            peer,
            cycle: cycles,
            phase: Phase::Expectation,
        }
        .check(selection, &mut result, budget)?;
    }
    Ok(result)
}
