//! Replay the exported operations on independent simulator state. Never
//! infer reproducibility from the originating plan's verdict alone.
mod captured;
use super::{
    PlanError, ReplayFailure, ReplayReport, StimulusStep, TestBench, TestFailure, TestReport,
};
use crate::{
    AssertId, ClockEvent, HwResetPolarity, RuntimeError, Simulator, Value, VcdWriter,
    runtime::AssertionMode,
};
pub(super) use captured::captured;
use std::{
    collections::{BTreeMap, BTreeSet},
    io::Write,
};

type Result<T> = std::result::Result<T, PlanError>;

#[derive(Debug, PartialEq, Eq)]
enum Outcome {
    Pass,
    Mismatch {
        path: String,
        expected: String,
        observed: String,
    },
    Assertion {
        id: AssertId,
        phase: &'static str,
        path: String,
        message: String,
    },
    // Plan-only checks such as strict assertion unknowns are deliberately
    // stronger than the baseline stimulus player's pass/fail contract.
    PlanOnly,
    EarlierFailure,
}

impl TestFailure {
    fn plan_only(&self, bench: &TestBench<'_>) -> bool {
        // Internal samples cannot be encoded by a physical port stimulus.
        // A different top-level mismatch still needs a verified replay.
        if matches!(
            self.code,
            "E_TEST_EXPECT" | "E_TEST_MONITOR" | "E_TEST_TIMEOUT" | "E_TEST_SCOREBOARD"
        ) && bench
            .observations
            .values()
            .any(|s| s.output().is_none() && self.path.as_deref() == Some(s.name))
        {
            return true;
        }
        match self.code {
            "E_TEST_TIMEOUT" | "E_TEST_SCOREBOARD" => {
                self.expected.is_none() || self.observed.is_none()
            }
            "E_TEST_EMPTY" | "E_TEST_COVERAGE" | "E_TEST_UNKNOWN" | "E_TEST_UNIQUE"
            | "E_TEST_RUNTIME" => true,
            _ => false,
        }
    }
}

impl Outcome {
    fn classify(
        &self,
        bench: &TestBench<'_>,
        failure: Option<&TestFailure>,
    ) -> Result<&'static str> {
        match (self, failure) {
            (Self::Pass, None) => Ok("pass"),
            (
                Self::Mismatch {
                    path,
                    expected,
                    observed,
                },
                Some(f),
            ) if f.path.as_ref() == Some(path)
                && f.expected.as_ref() == Some(expected)
                && f.observed.as_ref() == Some(observed) =>
            {
                Ok("mismatch")
            }
            (Self::Assertion { phase, path, .. }, Some(f))
                if f.code == "E_TEST_ASSERT"
                    && f.path.as_ref() == Some(path)
                    && f.phase == *phase =>
            {
                Ok("assertion")
            }
            (Self::Pass | Self::PlanOnly, Some(f)) if f.plan_only(bench) => Ok("plan_only"),
            _ => Err(PlanError::new(
                "replay",
                "concrete replay diverged from test verdict",
            )),
        }
    }
}

struct Player<'d, 'w> {
    sim: Simulator<'d>,
    vcd: Option<VcdWriter<&'w mut dyn Write>>,
    time: u64,
    index: usize,
    edges: Vec<ClockEvent>,
}

fn invalid(e: impl ToString) -> PlanError {
    PlanError::new("replay", e.to_string())
}

fn wave_error(e: impl ToString) -> PlanError {
    PlanError::new("vcd", e.to_string())
}

impl<'d, 'w> Player<'d, 'w> {
    fn play<'a>(
        mut sim: Simulator<'d>,
        steps: impl Iterator<Item = &'a StimulusStep>,
        out: Option<&'w mut dyn Write>,
    ) -> Result<Option<ReplayFailure>> {
        sim.set_log_sink(|_| {});
        let mut player = Self {
            vcd: out
                .map(|w| VcdWriter::new(w, sim.design()))
                .transpose()
                .map_err(wave_error)?,
            edges: Vec::new(),
            sim,
            time: 0,
            index: 0,
        };
        let mut first = None;
        for (index, step) in steps.enumerate() {
            player.index = index;
            first = player.step(step)?;
            if first.is_some() {
                break;
            }
        }
        if let Some(vcd) = player.vcd {
            vcd.finish().map_err(wave_error)?;
        }
        Ok(first)
    }

    // A hardware assertion aborts its edge before commit. Record the actual
    // failing pin levels as well, including the high clock on a failed rise.
    fn sample(
        &mut self,
        phase: &'static str,
        result: std::result::Result<(), RuntimeError>,
    ) -> Result<Option<ReplayFailure>> {
        if let Some(w) = &mut self.vcd {
            w.sample(self.time, &self.sim).map_err(wave_error)?;
            self.time += 1;
        }
        Ok(match result {
            Ok(()) => None,
            Err(RuntimeError::Assertion(a))
                if !matches!(
                    self.sim.assertions,
                    AssertionMode::Test { unknown: true, .. }
                ) =>
            {
                Some(ReplayFailure::Assertion {
                    step: self.index,
                    phase,
                    failure: a,
                })
            }
            Err(e) => Some(ReplayFailure::Runtime {
                step: self.index,
                phase,
                cycle: match &e {
                    RuntimeError::Assertion(a) => a.cycle,
                    RuntimeError::UniqueOverlap(a) => a.cycle,
                    RuntimeError::Invalid(_) => self.sim.cycle(),
                },
                message: e.to_string(),
            }),
        })
    }

    fn step(&mut self, step: &StimulusStep) -> Result<Option<ReplayFailure>> {
        for (name, bits) in &step.drive {
            self.sim
                .drive_named(name, bits.parse::<Value>().map_err(invalid)?)
                .map_err(invalid)?;
        }
        let result = self.sim.eval_comb();
        if let Some(end) = self.sample("drive", result)? {
            return Ok(Some(end));
        }
        if !step.clocks.is_empty() {
            for (phase, rising) in [("rising", true), ("falling", false)] {
                self.edges.clear();
                for name in &step.clocks {
                    let id = self.sim.clock(name).map_err(invalid)?;
                    self.edges.push(if rising {
                        ClockEvent::Rising(id)
                    } else {
                        ClockEvent::Falling(id)
                    });
                }
                let result = self.sim.step_clocks(&self.edges);
                if let Some(end) = self.sample(phase, result)? {
                    return Ok(Some(end));
                }
            }
        }
        for (name, expected) in &step.expect {
            let port = self.sim.port(name).map_err(invalid)?;
            let observed = self.sim.read(port);
            if observed != &expected.parse::<Value>().map_err(invalid)? {
                let source = &self.sim.design().signal(port).source;
                return Ok(Some(ReplayFailure::Mismatch {
                    step: self.index,
                    cycle: self.sim.cycle(),
                    path: source.path.clone(),
                    span: source.span(),
                    expected: expected.clone(),
                    observed: observed.to_binary(),
                }));
            }
        }
        Ok(None)
    }
}

impl TestBench<'_> {
    pub(super) fn verify_replay(
        &self,
        report: &mut TestReport,
        minimize: bool,
        vcd: Option<&mut dyn Write>,
    ) -> Result<()> {
        let steps = &mut report.stimulus;
        let (outcome, cycle) = self.play(steps.iter(), None)?;
        let kind = outcome.classify(self, report.failure.as_deref())?;
        let mut replay = ReplayReport {
            kind,
            cycle,
            original_steps: steps.len(),
            steps: steps.len(),
            attempts: 0,
            budget_exhausted: false,
        };
        // A timeout measures a duration. Even if the final wait also exports
        // a concrete mismatch, reducing it would discard that duration.
        if minimize
            && matches!(kind, "mismatch" | "assertion")
            && report
                .failure
                .as_ref()
                .is_some_and(|f| f.code != "E_TEST_TIMEOUT")
        {
            self.shrink(steps, &outcome, &mut replay)?;
            replay.steps = steps.len();
        }
        if report.failure.is_some()
            && let Some(w) = vcd
            && self.play(steps.iter(), Some(w))? != (outcome, replay.cycle)
        {
            return Err(invalid("failure waveform diverged from verified replay"));
        }
        report.replay = Some(replay);
        Ok(())
    }

    fn play<'a>(
        &self,
        mut steps: impl Iterator<Item = &'a StimulusStep>,
        out: Option<&mut dyn Write>,
    ) -> Result<(Outcome, Option<u64>)> {
        // Reduction deliberately ignores the time and step of the failure,
        // but it must preserve the same failure on the last retained step.
        Ok(match Player::play(self.simulator()?, &mut steps, out)? {
            None => (Outcome::Pass, None),
            Some(_) if steps.next().is_some() => (Outcome::EarlierFailure, None),
            Some(ReplayFailure::Assertion { phase, failure, .. }) => (
                Outcome::Assertion {
                    id: failure.assert_id,
                    path: failure.path,
                    message: failure.message,
                    phase,
                },
                Some(failure.cycle),
            ),
            Some(ReplayFailure::Mismatch {
                cycle,
                path,
                expected,
                observed,
                ..
            }) => (
                Outcome::Mismatch {
                    path,
                    expected,
                    observed,
                },
                Some(cycle),
            ),
            Some(ReplayFailure::Runtime { .. }) => (Outcome::PlanOnly, None),
        })
    }

    fn reset_anchors(&self, steps: &[StimulusStep]) -> Vec<bool> {
        let resets: BTreeMap<_, _> = self
            .design
            .top_ports()
            .iter()
            .filter_map(|p| {
                let reset = self.design.resets.iter().find(|r| r.signal == p.signal)?;
                let level = if reset.polarity == HwResetPolarity::ActiveHigh {
                    "1"
                } else {
                    "0"
                };
                Some((p.name.as_str(), level))
            })
            .collect();
        let mut active = BTreeSet::new();
        let mut previous = BTreeMap::new();
        steps
            .iter()
            .map(|step| {
                let mut changed = false;
                for (name, bits) in &step.drive {
                    if let Some(level) = resets.get(name.as_str()) {
                        changed |= previous.insert(name, bits) != Some(bits);
                        if bits == *level {
                            active.insert(name);
                        } else {
                            active.remove(name);
                        }
                    }
                }
                changed || !active.is_empty()
            })
            .collect()
    }

    /// Bounded contiguous deletion, keeping initialization, every reset
    /// sample and the final failing event. Fold skipped drives into the next
    /// sample so all retained events see their original held inputs.
    fn shrink(
        &self,
        steps: &mut Vec<StimulusStep>,
        target: &Outcome,
        stats: &mut ReplayReport,
    ) -> Result<()> {
        let mut pinned = self.reset_anchors(steps);
        let mut remaining = 500_000;
        loop {
            // Dropping a later pre-edge check can make earlier pulses
            // dispensable. Revisit them until a whole sweep makes no change.
            let before = steps.len();
            let mut span = before.saturating_sub(2);
            while span != 0 {
                let mut start = 1;
                while start + span < steps.len() {
                    let end = start + span;
                    if let Some(index) = pinned[start..end].iter().rposition(|&keep| keep) {
                        start += index + 1;
                        continue;
                    }
                    let cost = steps.len() - span;
                    if stats.attempts >= 128 || cost > remaining {
                        stats.budget_exhausted = true;
                        return Ok(());
                    }
                    stats.attempts += 1;
                    remaining -= cost;
                    let mut survivor = steps[end].clone();
                    for skipped in steps[start..end].iter().rev() {
                        for (pin, bits) in &skipped.drive {
                            if !survivor.drive.contains_key(pin) {
                                survivor.drive.insert(pin.clone(), bits.clone());
                            }
                        }
                    }
                    let candidate = steps[..start]
                        .iter()
                        .chain(std::iter::once(&survivor))
                        .chain(&steps[end + 1..]);
                    let (observed, cycle) = self.play(candidate, None)?;
                    if observed == *target {
                        stats.cycle = cycle;
                        steps[end] = survivor;
                        steps.drain(start..end);
                        pinned.drain(start..end);
                    } else {
                        start = end;
                    }
                }
                span /= 2;
            }
            if steps.len() == before {
                return Ok(());
            }
        }
    }
}
