mod observe;
use observe::Sample;

use super::{
    Observation, ObservedReport, PlanError, RunOptions, StimulusStep, TestBench, TestFailure,
    TestReport,
    compile::{Binding, Completion, Port, ReadSignal, Step},
};
use crate::{
    ClockEvent, Logic, RuntimeError, Simulator, Value, batch_stimulus_word, runtime::AssertionMode,
};
use std::collections::BTreeMap;

type Verdict<T = ()> = Result<T, Box<TestFailure>>;

pub(super) fn simulator(design: &crate::SimDesign) -> Simulator<'_> {
    let mut sim = Simulator::new(design);
    sim.strict_unique = true;
    sim.assertions = AssertionMode::Test {
        checked: 0,
        unknown: false,
    };
    sim
}

impl TestBench<'_> {
    /// Start a fresh simulator. Only a configuration error prevents a report.
    /// A failed DUT check is returned in the report with its first location.
    pub fn run(&self, options: RunOptions) -> Result<TestReport, PlanError> {
        self.run_inner(options, None, None)
    }

    /// Capture a replay. On failure only, write its VCD through the failing
    /// sample. Times follow the same drive/rise/fall ordering as `sim --stimulus`.
    pub fn run_with_failure_vcd(
        &self,
        options: RunOptions,
        out: &mut dyn std::io::Write,
    ) -> Result<TestReport, PlanError> {
        self.run_inner(options, Some(out), None)
    }

    /// Execute the same checks as [`Self::run`] and retain values for the
    /// aliases in `observe`. Pass a writer to capture a failure waveform as
    /// in [`Self::run_with_failure_vcd`]. Snapshots always use the original
    /// run, even when the replay is minimized.
    pub fn run_observed(
        &self,
        options: RunOptions,
        out: Option<&mut dyn std::io::Write>,
    ) -> Result<ObservedReport, PlanError> {
        let mut observations = BTreeMap::new();
        let report = self.run_inner(options, out, Some(&mut observations))?;
        Ok(ObservedReport {
            report,
            observations,
        })
    }

    pub(super) fn simulator(&self) -> Result<Simulator<'_>, PlanError> {
        let mut sim = simulator(self.design);
        for clock in &self.clocks {
            sim.drive(clock.port.id, Value::zero(1))
                .map_err(|e| PlanError::new(clock.port.name, e.to_string()))?;
        }
        Ok(sim)
    }

    fn run_inner(
        &self,
        options: RunOptions,
        out: Option<&mut dyn std::io::Write>,
        observations: Option<&mut BTreeMap<String, Observation>>,
    ) -> Result<TestReport, PlanError> {
        let capture = options.capture || options.minimize || out.is_some();
        if capture && self.capture_cost > 64 * 1024 * 1024 {
            return Err(PlanError::new(
                "capture",
                "worst-case replay exceeds 64 MiB budget",
            ));
        }
        let sim = self.simulator()?;
        let top = &self.design.instances[0];
        let mut report = TestReport {
            schema_version: 1,
            top: top.source.path.clone(),
            params: self.design.families[top.template.0].parameters.clone(),
            seed: options.seed.unwrap_or(self.seed),
            status: "PASS",
            ticks: 0,
            cycles: 0,
            checks: 0,
            assertions: 0,
            monitors: Default::default(),
            scoreboards: Default::default(),
            coverage: Default::default(),
            logs: Vec::new(),
            omitted_logs: 0,
            failure: None,
            replay: None,
            stimulus: Vec::new(),
        };
        report.initialize_observers(self);
        let mut run = Execution {
            sim,
            report,
            capture,
            log_bytes: 0,
            step: 0,
            iteration: 0,
            phase: "drive",
            due: vec![false; self.clocks.len()],
            fired: vec![false; self.clocks.len()],
            events: Vec::with_capacity(self.clocks.len()),
        };
        if let Err(failure) = run.execute(self) {
            run.report.status = "FAIL";
            run.report.failure = Some(failure);
        }
        run.report.cycles = run.sim.cycle();
        if let AssertionMode::Test { checked, .. } = run.sim.assertions {
            run.report.assertions = checked;
        }
        if let Some(samples) = observations {
            for (alias, signal) in &self.observations {
                samples.insert(alias.clone(), run.snapshot(*signal));
            }
        }
        drop(run.sim);
        if capture {
            self.verify_replay(&mut run.report, options.minimize, out)?;
        }
        Ok(run.report)
    }
}

struct Execution<'d> {
    sim: Simulator<'d>,
    report: TestReport,
    capture: bool,
    log_bytes: usize,
    step: usize,
    iteration: u64,
    phase: &'static str,
    due: Vec<bool>,
    fired: Vec<bool>,
    events: Vec<ClockEvent>,
}

impl Execution<'_> {
    fn snapshot(&self, signal: ReadSignal<'_>) -> Observation {
        Observation {
            path: signal.name.into(),
            width: signal.width,
            value: self.sim.read(signal.id).to_binary(),
            tick: self.report.ticks - 1,
            cycle: self.report.cycles,
            // Finish checks see the last settled state.
            phase: if self.phase == "finish" {
                "post"
            } else {
                self.phase
            },
        }
    }

    fn fail(&self, code: &'static str, message: impl Into<String>) -> Box<TestFailure> {
        Box::new(TestFailure {
            code,
            step: self.step,
            iteration: self.iteration,
            tick: self.report.ticks - 1,
            cycle: self.sim.cycle(),
            phase: self.phase,
            message: message.into(),
            path: None,
            observer: None,
            transaction: None,
            expected: None,
            observed: None,
            span: None,
        })
    }

    fn runtime(&self, error: RuntimeError) -> Box<TestFailure> {
        let (code, path, span) = match &error {
            RuntimeError::Assertion(a) => {
                let code = if matches!(
                    self.sim.assertions,
                    AssertionMode::Test { unknown: true, .. }
                ) {
                    "E_TEST_UNKNOWN"
                } else {
                    "E_TEST_ASSERT"
                };
                (code, &a.path, a.span)
            }
            RuntimeError::UniqueOverlap(a) => ("E_TEST_UNIQUE", &a.path, a.span),
            RuntimeError::Invalid(_) => return self.fail("E_TEST_RUNTIME", error.to_string()),
        };
        let mut failure = self.fail(code, error.to_string());
        if let RuntimeError::Assertion(a) = &error {
            failure.cycle = a.cycle;
        }
        failure.path = Some(path.clone());
        failure.span = Some(span);
        failure
    }

    fn execute(&mut self, bench: &TestBench<'_>) -> Verdict {
        for (index, step) in bench.steps.iter().enumerate() {
            self.step = index;
            for iteration in 0..step.repeat {
                self.iteration = iteration;
                for offset in 0..step.limit {
                    let result = self.tick(bench, step, offset);
                    for line in self.sim.log_lines.drain(..) {
                        self.log_bytes = self.log_bytes.saturating_add(line.len() + 32);
                        if self.log_bytes <= 1024 * 1024 {
                            self.report.logs.push(line);
                        } else {
                            self.report.omitted_logs += 1;
                        }
                    }
                    if result? {
                        break;
                    }
                }
            }
        }
        self.phase = "finish";
        for (fired, clock) in self.fired.iter().zip(&bench.clocks) {
            if !fired {
                return Err(self.fail(
                    "E_TEST_EMPTY",
                    format!("clock {} never pulsed", clock.port.name),
                ));
            }
        }
        self.finish_observers(bench)?;
        if self.report.checks == 0
            && matches!(self.sim.assertions, AssertionMode::Test { checked: 0, .. })
        {
            return Err(self.fail(
                "E_TEST_EMPTY",
                "no output checks or enabled hardware assertions executed",
            ));
        }
        Ok(())
    }

    fn drive(&mut self, port: Port<'_>, value: Value) -> Verdict {
        if let Some(trace) = self.report.stimulus.last_mut() {
            trace.drive.insert(port.name.into(), value.to_binary());
        }
        self.sim.drive(port.id, value).map_err(|e| self.runtime(e))
    }

    fn in_reset(&self, bench: &TestBench<'_>, clock: usize) -> Verdict<bool> {
        let mut unknown = None;
        for (reset, active) in &bench.clocks[clock].masks {
            let level = self.sim.read(reset.id).truth();
            if level == *active {
                return Ok(true);
            }
            if level == Logic::X {
                unknown = Some(reset.name);
            }
        }
        if let Some(name) = unknown {
            return Err(self.fail(
                "E_TEST_UNKNOWN",
                format!("indeterminate reset {name} during transfer"),
            ));
        }
        Ok(false)
    }

    fn tick(&mut self, bench: &TestBench<'_>, step: &Step<'_>, offset: u64) -> Verdict<bool> {
        let tick = self.report.ticks;
        self.report.ticks += 1;
        self.phase = "drive";
        if self.capture {
            self.report.stimulus.push(StimulusStep::default());
        }
        for reset in &bench.resets {
            if tick == 0 || tick == reset.ticks {
                let high = (tick < reset.ticks) == reset.high;
                self.drive(reset.port, Value::from_u64(1, high.into()))?;
            }
        }
        if offset == 0 {
            for pin in &step.drive {
                self.drive(pin.port, pin.value.clone())?;
            }
        }
        for source in &step.random {
            if offset == 0 || !source.hold {
                // Use the existing SplitMix64 primitive and multiply-high
                // range mapping, including the full 2^64-element interval.
                let word =
                    batch_stimulus_word(self.report.seed, 0, tick + 1, source.port.id.0 as u64, 0);
                let count = u128::from(source.max) + 1 - u128::from(source.min);
                let value = source.min + ((u128::from(word) * count) >> 64) as u64;
                self.drive(source.port, Value::from_u64(source.port.width, value))?;
            }
        }
        self.sim.eval_comb().map_err(|e| self.runtime(e))?;
        self.phase = "pre";
        self.events.clear();
        for (i, clock) in bench.clocks.iter().enumerate() {
            self.due[i] = tick % clock.period == clock.phase;
            if self.due[i] {
                self.events.push(ClockEvent::Rising(clock.domain));
                self.fired[i] = true;
            }
        }
        self.observe(bench, Sample::Pre)?;
        let accepted = if let Completion::Handshake {
            clock,
            valid,
            ready,
        } = &step.completion
            && self.due[*clock]
            && !self.in_reset(bench, *clock)?
        {
            let pair = (
                self.sim.read(valid.id).truth(),
                self.sim.read(ready.id).truth(),
            );
            match pair {
                (Logic::One, Logic::One) => {
                    if let Some(trace) = self.report.stimulus.last_mut() {
                        let output = if valid.direction == crate::HwDirection::Out {
                            valid
                        } else {
                            ready
                        };
                        trace.expect.insert(output.name.into(), "1".into());
                    }
                    true
                }
                (Logic::Zero, _) | (_, Logic::Zero) => false,
                _ => {
                    return Err(self.fail(
                        "E_TEST_UNKNOWN",
                        format!(
                            "indeterminate handshake {}={}, {}={}",
                            valid.name,
                            self.sim.read(valid.id),
                            ready.name,
                            self.sim.read(ready.id)
                        ),
                    ));
                }
            }
        } else {
            false
        };
        if !self.events.is_empty() {
            if self
                .report
                .stimulus
                .last()
                .is_some_and(|s| !s.expect.is_empty())
            {
                self.report.stimulus.push(StimulusStep::default());
            }
            if let Some(trace) = self.report.stimulus.last_mut() {
                trace.clocks.extend(
                    bench
                        .clocks
                        .iter()
                        .zip(&self.due)
                        .filter(|(_, due)| **due)
                        .map(|(c, _)| c.port.name.to_owned()),
                );
            }
            self.phase = "rising";
            self.sim
                .step_clocks(&self.events)
                .map_err(|e| self.runtime(e))?;
            self.phase = "falling";
            for event in &mut self.events {
                if let ClockEvent::Rising(id) = event {
                    *event = ClockEvent::Falling(*id);
                }
            }
            self.sim
                .step_clocks(&self.events)
                .map_err(|e| self.runtime(e))?;
        }
        self.phase = "post";
        self.observe(bench, Sample::Post)?;
        let last = offset + 1 == step.limit;
        match &step.completion {
            Completion::LastTick if !last => return Ok(false),
            Completion::Until(checks) => {
                if let Some(check) = checks
                    .iter()
                    .find(|c| self.sim.read(c.signal.id) != &c.value)
                {
                    if !last {
                        return Ok(false);
                    }
                    return Err(self.mismatch(
                        "E_TEST_TIMEOUT",
                        check,
                        format!("wait timed out after {} ticks", step.limit),
                    ));
                }
                if let Some(trace) = self.report.stimulus.last_mut() {
                    for c in checks {
                        trace.record(c);
                    }
                }
                self.report.checks += checks.len() as u64;
            }
            Completion::Handshake {
                clock,
                valid,
                ready,
            } => {
                if !accepted {
                    if !last {
                        return Ok(false);
                    }
                    return Err(self.fail(
                        "E_TEST_TIMEOUT",
                        format!(
                            "handshake {} and {} on {} timed out after {} ticks",
                            valid.name, ready.name, bench.clocks[*clock].port.name, step.limit
                        ),
                    ));
                }
                self.report.checks += 1;
            }
            Completion::LastTick => {}
        }
        for check in &step.expect {
            self.check(check)?;
        }
        Ok(true)
    }

    fn check(&mut self, check: &Binding<'_>) -> Verdict {
        self.report.checks += 1;
        if self.sim.read(check.signal.id) != &check.value {
            let label = if check.signal.output().is_some() {
                "output mismatch"
            } else {
                "internal signal mismatch"
            };
            return Err(self.mismatch("E_TEST_EXPECT", check, label.into()));
        }
        if let Some(trace) = self.report.stimulus.last_mut() {
            trace.record(check);
        }
        Ok(())
    }

    fn mismatch(
        &mut self,
        code: &'static str,
        check: &Binding<'_>,
        label: String,
    ) -> Box<TestFailure> {
        let expected = check.value.to_binary();
        let observed = self.sim.read(check.signal.id).to_binary();
        if let Some(trace) = self.report.stimulus.last_mut() {
            trace.record(check);
        }
        let source = &self.sim.design().signal(check.signal.id).source;
        let mut failure = self.fail(
            code,
            format!(
                "{label} on {}: expected {expected}, observed {observed}",
                check.signal.name
            ),
        );
        failure.path = Some(source.path.clone());
        failure.span = Some(source.span());
        failure.expected = Some(expected);
        failure.observed = Some(observed);
        failure
    }
}

impl StimulusStep {
    fn record(&mut self, check: &Binding<'_>) {
        if let Some(output) = check.signal.output() {
            self.expect
                .insert(output.name.into(), check.value.to_binary());
        }
    }
}
