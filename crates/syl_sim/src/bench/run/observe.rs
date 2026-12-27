use super::{Execution, TestBench, TestFailure, TestReport, Verdict};
use crate::{
    HwBinaryOp, Logic,
    bench::{
        CoverageReport, ScoreboardReport,
        compile::{Action, Binding, Observer},
    },
};

pub(super) enum Sample {
    Pre,
    Post,
}

impl TestReport {
    pub(super) fn initialize_observers(&mut self, bench: &TestBench<'_>) {
        for observer in &bench.observers {
            let name = observer.name.clone();
            match &observer.action {
                Action::Monitor(_) => {
                    self.monitors.insert(name, 0);
                }
                Action::Scoreboard { expected, .. } => {
                    self.scoreboards.insert(
                        name,
                        ScoreboardReport {
                            expected: expected.len(),
                            observed: 0,
                            matched: 0,
                        },
                    );
                }
                Action::Coverage { min_hits } => {
                    self.coverage.insert(
                        name,
                        CoverageReport {
                            min_hits: *min_hits,
                            hits: 0,
                        },
                    );
                }
            }
        }
    }
}

impl Execution<'_> {
    pub(super) fn observe(&mut self, bench: &TestBench<'_>, phase: Sample) -> Verdict {
        for observer in &bench.observers {
            let sample = match (observer.clock, &phase) {
                (Some(clock), Sample::Pre) => {
                    self.due[clock]
                        && (!matches!(observer.action, Action::Scoreboard { .. })
                            || !self.in_reset(bench, clock)?)
                }
                (None, Sample::Post) => true,
                _ => false,
            };
            if !sample || !self.enabled(observer)? {
                continue;
            }
            let name = &observer.name;
            if !matches!(observer.action, Action::Coverage { .. })
                && let Some(trace) = self.report.stimulus.last_mut()
            {
                for c in &observer.when {
                    if c.port.direction != crate::HwDirection::In {
                        trace.expect.insert(c.port.name.into(), c.value.to_binary());
                    }
                }
            }
            match &observer.action {
                Action::Monitor(checks) => {
                    *self.report.monitors.get_mut(name).expect("bound monitor") += 1;
                    for check in checks {
                        self.check(check).map_err(|mut f| {
                            f.code = "E_TEST_MONITOR";
                            annotate(f, name, None)
                        })?;
                    }
                }
                Action::Scoreboard { port, expected } => {
                    let stats = self
                        .report
                        .scoreboards
                        .get_mut(name)
                        .expect("bound scoreboard");
                    let index = stats.observed;
                    stats.observed += 1;
                    let Some(check) = expected.get(index) else {
                        let source = &self.sim.design().signal(port.id).source;
                        let observed = self.sim.read(port.id).to_binary();
                        let mut f = self.fail(
                            "E_TEST_SCOREBOARD",
                            format!("unexpected extra {}={observed}", port.name),
                        );
                        f.path = Some(source.path.clone());
                        f.span = Some(source.span());
                        f.observed = Some(observed);
                        return Err(annotate(f, name, Some(index)));
                    };
                    self.check(check).map_err(|mut f| {
                        f.code = "E_TEST_SCOREBOARD";
                        annotate(f, name, Some(index))
                    })?;
                    self.report
                        .scoreboards
                        .get_mut(name)
                        .expect("bound scoreboard")
                        .matched += 1;
                }
                Action::Coverage { .. } => {
                    self.report.coverage.get_mut(name).expect("bound bin").hits += 1;
                }
            }
        }
        Ok(())
    }

    fn enabled(&self, observer: &Observer<'_>) -> Verdict<bool> {
        // A known false term masks an unknown (e.g. reset alongside
        // uninitialized valid). Otherwise an unknown must not drop a transfer.
        let mut unknown: Option<&Binding> = None;
        for check in &observer.when {
            let actual = self.sim.read(check.port.id);
            if actual == &check.value {
                continue;
            }
            if !check.value.is_known()
                || actual.is_known()
                || actual
                    .binary(HwBinaryOp::Eq, &check.value)
                    .map_err(|e| self.fail("E_TEST_RUNTIME", e))?
                    .truth()
                    == Logic::Zero
            {
                return Ok(false);
            }
            unknown = Some(check);
        }
        if let Some(check) = unknown {
            let source = &self.sim.design().signal(check.port.id).source;
            let observed = self.sim.read(check.port.id).to_binary();
            let mut f = self.fail(
                "E_TEST_UNKNOWN",
                format!("indeterminate guard {}={observed}", check.port.name),
            );
            f.path = Some(source.path.clone());
            f.span = Some(source.span());
            f.observed = Some(observed);
            f.expected = Some(check.value.to_binary());
            return Err(annotate(f, &observer.name, None));
        }
        Ok(true)
    }

    pub(super) fn finish_observers(&mut self, bench: &TestBench<'_>) -> Verdict {
        for observer in &bench.observers {
            let name = &observer.name;
            match &observer.action {
                Action::Monitor(_) if self.report.monitors[name] == 0 => {
                    let f = self.fail("E_TEST_EMPTY", "monitor was never enabled");
                    return Err(annotate(f, name, None));
                }
                Action::Scoreboard { port, expected } => {
                    let matched = self.report.scoreboards[name].matched;
                    if let Some(next) = expected.get(matched) {
                        let source = &self.sim.design().signal(port.id).source;
                        let mut f = self.fail(
                            "E_TEST_SCOREBOARD",
                            format!(
                                "missing {} transactions on {}, next expected {}",
                                expected.len() - matched,
                                port.name,
                                next.value
                            ),
                        );
                        f.path = Some(source.path.clone());
                        f.span = Some(source.span());
                        f.expected = Some(next.value.to_binary());
                        return Err(annotate(f, name, Some(matched)));
                    }
                }
                Action::Coverage { min_hits } => {
                    let hits = self.report.coverage[name].hits;
                    if hits < *min_hits {
                        let f = self.fail(
                            "E_TEST_COVERAGE",
                            format!("coverage had {hits} hits, required {min_hits}"),
                        );
                        return Err(annotate(f, name, None));
                    }
                    self.report.checks += u64::from(observer.checks_dut());
                }
                Action::Monitor(_) => {}
            }
        }
        Ok(())
    }
}

fn annotate(mut f: Box<TestFailure>, name: &str, transaction: Option<usize>) -> Box<TestFailure> {
    f.observer = Some(name.to_owned());
    f.transaction = transaction;
    f.message = match transaction {
        Some(i) => format!("{name}[{i}]: {}", f.message),
        None => format!("{name}: {}", f.message),
    };
    f
}
