//! Replay the exported operations on independent simulator state. Never
//! infer reproducibility from the originating plan's verdict alone.
use super::{PlanError, ReplayReport, StimulusStep, TestBench, TestFailure, TestReport};
use crate::{
    AssertId, ClockEvent, HwResetPolarity, RuntimeError, Simulator, Value, VcdWriter,
    runtime::AssertionMode,
};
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
    fn plan_only(&self) -> bool {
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
    fn classify(&self, failure: Option<&TestFailure>) -> Result<&'static str> {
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
            (Self::Pass | Self::PlanOnly, Some(f)) if f.plan_only() => Ok("plan_only"),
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
    failure_cycle: Option<u64>,
    edges: Vec<ClockEvent>,
}

fn invalid(e: impl ToString) -> PlanError {
    PlanError::new("replay", e.to_string())
}

impl Player<'_, '_> {
    // A hardware assertion aborts its edge before commit. Record the actual
    // failing pin levels as well, including the high clock on a failed rise.
    fn sample(
        &mut self,
        phase: &'static str,
        result: std::result::Result<(), RuntimeError>,
    ) -> Result<Option<Outcome>> {
        if let Some(w) = &mut self.vcd {
            w.sample(self.time, &self.sim).map_err(invalid)?;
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
                self.failure_cycle = Some(a.cycle);
                Some(Outcome::Assertion {
                    id: a.assert_id,
                    phase,
                    path: a.path,
                    message: a.message,
                })
            }
            Err(_) => Some(Outcome::PlanOnly),
        })
    }

    fn step(&mut self, step: &StimulusStep) -> Result<Outcome> {
        for (name, bits) in &step.drive {
            self.sim
                .drive_named(name, bits.parse::<Value>().map_err(invalid)?)
                .map_err(invalid)?;
        }
        let result = self.sim.eval_comb();
        if let Some(end) = self.sample("drive", result)? {
            return Ok(end);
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
                    return Ok(end);
                }
            }
        }
        for (name, expected) in &step.expect {
            let port = self.sim.port(name).map_err(invalid)?;
            let observed = self.sim.read(port);
            if observed != &expected.parse::<Value>().map_err(invalid)? {
                self.failure_cycle = Some(self.sim.cycle());
                return Ok(Outcome::Mismatch {
                    path: self.sim.design().signal(port).source.path.clone(),
                    expected: expected.clone(),
                    observed: observed.to_binary(),
                });
            }
        }
        Ok(Outcome::Pass)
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
        let kind = outcome.classify(report.failure.as_deref())?;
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
        steps: impl Iterator<Item = &'a StimulusStep>,
        out: Option<&mut dyn Write>,
    ) -> Result<(Outcome, Option<u64>)> {
        let mut sim = self.simulator()?;
        sim.set_log_sink(|_| {});
        let mut player = Player {
            sim,
            vcd: out
                .map(|w| VcdWriter::new(w, self.design))
                .transpose()
                .map_err(invalid)?,
            time: 0,
            failure_cycle: None,
            edges: Vec::with_capacity(self.clocks.len()),
        };
        let mut steps = steps.peekable();
        let mut outcome = Outcome::Pass;
        while let Some(step) = steps.next() {
            outcome = player.step(step)?;
            if outcome != Outcome::Pass {
                if steps.peek().is_some() {
                    outcome = Outcome::EarlierFailure;
                }
                break;
            }
        }
        if let Some(vcd) = player.vcd {
            vcd.finish().map_err(invalid)?;
        }
        Ok((outcome, player.failure_cycle))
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
