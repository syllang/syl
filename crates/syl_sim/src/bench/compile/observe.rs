use super::{Binder, Binding, HwDirection, MAX_TICKS, PlanError, Port, Result, schema};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug)]
pub(in crate::bench) struct Observer<'d> {
    pub name: String,
    pub clock: Option<usize>,
    pub when: Vec<Binding<'d>>,
    pub action: Action<'d>,
}

#[derive(Debug)]
pub(in crate::bench) enum Action<'d> {
    Monitor(Vec<Binding<'d>>),
    Scoreboard {
        port: Port<'d>,
        expected: Vec<Binding<'d>>,
    },
    Coverage {
        min_hits: u64,
    },
}

impl Observer<'_> {
    pub(in crate::bench) fn checks_dut(&self) -> bool {
        match self.action {
            Action::Coverage { min_hits } => {
                min_hits > 0
                    && self
                        .when
                        .iter()
                        .any(|b| b.port.direction != HwDirection::In)
            }
            _ => true,
        }
    }
}

impl<'d> Binder<'d> {
    pub(super) fn observers(&mut self, doc: &schema::Document) -> Result<Vec<Observer<'d>>> {
        let mut names = BTreeSet::new();
        for name in doc
            .monitors
            .keys()
            .chain(doc.scoreboards.keys())
            .chain(doc.coverage.keys())
        {
            if name.trim().is_empty() || name.contains(char::is_control) || !names.insert(name) {
                return Err(PlanError::new(
                    name,
                    "expected a unique, nonempty observer name",
                ));
            }
        }
        let mut observers = Vec::new();
        for (name, monitor) in &doc.monitors {
            let path = format!("monitors.{name}");
            if monitor.expect.is_empty() {
                return Err(PlanError::new(path, "expected at least one output check"));
            }
            let expect = self.outputs(&format!("{path}.expect"), &monitor.expect)?;
            observers.push(self.observer(
                name,
                monitor.clock.as_deref(),
                &monitor.when,
                Action::Monitor(expect),
            )?);
        }
        for (name, scoreboard) in &doc.scoreboards {
            let path = format!("scoreboards.{name}");
            let port = self.port(&path, &scoreboard.port)?;
            if port.direction == HwDirection::In {
                return Err(PlanError::new(path, "expected a DUT output or inout"));
            }
            if !(1..=65_536).contains(&scoreboard.expected.len()) {
                return Err(PlanError::new(path, "expected 1..=65536 ordered values"));
            }
            let expected = scoreboard
                .expected
                .iter()
                .enumerate()
                .map(|(i, literal)| {
                    let value = self.literal(&format!("{path}.expected[{i}]"), port, literal)?;
                    Ok(Binding { port, value })
                })
                .collect::<Result<_>>()?;
            observers.push(self.observer(
                name,
                scoreboard.clock.as_deref(),
                &scoreboard.when,
                Action::Scoreboard { port, expected },
            )?);
        }
        for (name, bin) in &doc.coverage {
            let path = format!("coverage.{name}");
            if bin.when.is_empty() || bin.min_hits > MAX_TICKS {
                return Err(PlanError::new(
                    path,
                    format!("expected a nonempty condition and min_hits <= {MAX_TICKS}"),
                ));
            }
            observers.push(self.observer(
                name,
                bin.clock.as_deref(),
                &bin.when,
                Action::Coverage {
                    min_hits: bin.min_hits,
                },
            )?);
        }
        Ok(observers)
    }

    fn observer(
        &mut self,
        name: &str,
        clock: Option<&str>,
        when: &BTreeMap<String, schema::Literal>,
        action: Action<'d>,
    ) -> Result<Observer<'d>> {
        let group = match action {
            Action::Monitor(_) => "monitors",
            Action::Scoreboard { .. } => "scoreboards",
            Action::Coverage { .. } => "coverage",
        };
        let path = &format!("{group}.{name}");
        let clock = clock.map(|c| self.clock(path, c)).transpose()?;
        let when = self.bindings(&format!("{path}.when"), when, false)?;
        let ticks = self.budget.ticks;
        let samples = clock.map_or(ticks, |i| {
            let c = &self.clocks[i];
            (ticks - c.phase).div_ceil(c.period)
        });
        let guard_cost: usize = when
            .iter()
            .map(|b| b.port.width.div_ceil(64) as usize)
            .sum();
        self.budget.charge(path, ticks, 1)?;
        self.budget.charge(path, samples, guard_cost)?;
        let (checks, count) = match &action {
            Action::Monitor(checks) => (checks.as_slice(), samples),
            Action::Scoreboard { expected, .. } => {
                (&expected[..1], samples.min(expected.len() as u64))
            }
            Action::Coverage { .. } => (&[][..], 0),
        };
        self.budget.charge(
            path,
            count,
            checks
                .iter()
                .map(|b| b.port.width.div_ceil(64) as usize)
                .sum(),
        )?;
        // Checking a pre-edge sample in the portable format may require
        // inserting a separate settle step immediately before the pulse.
        let guards: u64 = when
            .iter()
            .filter(|b| b.port.direction != HwDirection::In)
            .map(|b| b.port.capture_cost())
            .sum();
        self.budget.capture +=
            count * (128 + guards + checks.iter().map(|b| b.port.capture_cost()).sum::<u64>());
        Ok(Observer {
            name: name.into(),
            clock,
            when,
            action,
        })
    }
}
