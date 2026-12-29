mod observe;
mod reset;
pub(super) use observe::{Action, Observer};

use super::{MAX_TICKS, PlanError, TestBench, schema};
use crate::{DomainId, HwDirection, HwResetPolarity, SignalId, SimDesign, Value, runtime};
use std::collections::BTreeMap;

type Result<T> = std::result::Result<T, PlanError>;

#[derive(Debug, Clone, Copy)]
pub(super) struct Port<'d> {
    pub name: &'d str,
    pub id: SignalId,
    pub width: u32,
    pub direction: HwDirection,
    control: bool,
    scheduled: bool,
}

impl Port<'_> {
    fn capture_cost(self) -> u64 {
        // Account for map nodes, strings and the exact-width bit pattern.
        640 + self.name.len() as u64 + u64::from(self.width)
    }
}

#[derive(Debug)]
pub(super) struct Clock<'d> {
    pub port: Port<'d>,
    pub domain: DomainId,
    pub period: u64,
    pub phase: u64,
    pub masks: Vec<(Port<'d>, crate::Logic)>,
}

#[derive(Debug)]
pub(super) struct Reset<'d> {
    pub port: Port<'d>,
    pub high: bool,
    pub ticks: u64,
}

#[derive(Debug)]
pub(super) struct Binding<'d> {
    pub port: Port<'d>,
    pub value: Value,
}

#[derive(Debug)]
pub(super) struct Random<'d> {
    pub port: Port<'d>,
    pub min: u64,
    pub max: u64,
    pub hold: bool,
}

#[derive(Debug)]
pub(super) enum Completion<'d> {
    LastTick,
    Until(Vec<Binding<'d>>),
    Handshake {
        clock: usize,
        valid: Port<'d>,
        ready: Port<'d>,
    },
}

#[derive(Debug)]
pub(super) struct Step<'d> {
    pub drive: Vec<Binding<'d>>,
    pub random: Vec<Random<'d>>,
    pub expect: Vec<Binding<'d>>,
    pub repeat: u64,
    pub limit: u64,
    pub completion: Completion<'d>,
}

/// Keep a tiny plan with enormous repeat counts, port widths or many
/// simultaneous observers from expanding into unbounded work or storage.
#[derive(Default)]
struct Budget {
    ticks: u64,
    operations: u64,
    bits: u64,
    capture: u64,
}

impl Budget {
    fn charge(&mut self, path: &str, ticks: u64, operations: usize) -> Result<()> {
        self.operations = self
            .operations
            .saturating_add(ticks.saturating_mul(operations as u64));
        if self.operations > 64 * 1024 * 1024 {
            return Err(PlanError::new(path, "plan exceeds operation budget"));
        }
        Ok(())
    }
}

struct Binder<'d> {
    ports: BTreeMap<&'d str, Port<'d>>,
    clocks: Vec<Clock<'d>>,
    resets: Vec<Reset<'d>>,
    budget: Budget,
}

pub(super) fn validate_design(design: &SimDesign) -> Result<()> {
    if design.instances.is_empty() {
        return Err(PlanError::new("top", "missing simulation top"));
    }
    if let Some(external) = design.externs.first() {
        let path = &design.instances[external.instance.0].source.path;
        return Err(PlanError::new(
            "top",
            format!("unregistered extern cell {path}"),
        ));
    }
    let slots = design
        .memories
        .iter()
        .map(|m| u64::from(m.depth) * u64::from(m.width.div_ceil(64).max(2)))
        .chain(
            design
                .signals
                .iter()
                .map(|s| u64::from(s.width.div_ceil(64).max(2))),
        )
        .fold(0u64, u64::saturating_add);
    if slots > 8 * 1024 * 1024 {
        return Err(PlanError::new(
            "top",
            "design exceeds test simulator storage budget",
        ));
    }
    Ok(())
}

pub(super) fn bind<'d>(doc: &schema::Document, design: &'d SimDesign) -> Result<TestBench<'d>> {
    let top = design
        .instances
        .first()
        .filter(|i| i.source.path == doc.top)
        .ok_or_else(|| PlanError::new("top", "plan and design have different top cells"))?;
    let family = design
        .families
        .get(top.template.0)
        .ok_or_else(|| PlanError::new("top", "missing top specialization"))?;
    for (key, value) in &doc.params {
        if family.parameters.get(key) != Some(value) {
            return Err(PlanError::new(
                format!("params.{key}"),
                "wrong design specialization",
            ));
        }
    }
    validate_design(design)?;
    let sources = runtime::clock_sources(design);
    let ports = design
        .top_ports()
        .iter()
        .map(|p| {
            let port = Port {
                name: &p.name,
                id: p.signal,
                direction: p.direction,
                width: design.signal(p.signal).width,
                control: sources.contains(&p.signal)
                    || design.resets.iter().any(|r| r.signal == p.signal),
                scheduled: doc.clocks.contains_key(&p.name) || doc.resets.contains_key(&p.name),
            };
            (port.name, port)
        })
        .collect();
    let mut binder = Binder {
        ports,
        clocks: Vec::new(),
        resets: Vec::new(),
        budget: Budget::default(),
    };
    binder.schedule(doc, design, &sources)?;
    let mut steps = Vec::new();
    for (i, step) in doc.steps.iter().enumerate() {
        steps.push(binder.step(&format!("steps[{i}]"), step)?);
    }
    binder.check_initial_drives(&doc.steps[0])?;
    for clock in &binder.clocks {
        if clock.phase >= binder.budget.ticks {
            return Err(PlanError::new(
                format!("clocks.{}", clock.port.name),
                "no scheduled pulse within the test",
            ));
        }
    }
    binder.bind_resets(design, &sources)?;
    let observers = binder.observers(doc)?;
    let checks = steps
        .iter()
        .any(|s| !s.expect.is_empty() || !matches!(s.completion, Completion::LastTick));
    if !checks && design.assertions.is_empty() && !observers.iter().any(Observer::checks_dut) {
        return Err(PlanError::new(
            "steps",
            "plan has no DUT checks or hardware assertions",
        ));
    }
    Ok(TestBench {
        design,
        seed: doc.seed,
        clocks: binder.clocks,
        resets: binder.resets,
        steps,
        observers,
        capture_cost: binder.budget.capture,
    })
}

impl<'d> Binder<'d> {
    fn port(&self, path: &str, name: &str) -> Result<Port<'d>> {
        self.ports
            .get(name)
            .copied()
            .ok_or_else(|| PlanError::new(path, format!("unknown top port {name:?}")))
    }

    fn clock(&self, path: &str, name: &str) -> Result<usize> {
        self.clocks
            .iter()
            .position(|c| c.port.name == name)
            .ok_or_else(|| PlanError::new(path, format!("unknown scheduled clock {name:?}")))
    }

    fn schedule(
        &mut self,
        doc: &schema::Document,
        design: &SimDesign,
        sources: &[SignalId],
    ) -> Result<()> {
        for (name, timing) in &doc.clocks {
            let path = format!("clocks.{name}");
            let port = self.port(&path, name)?;
            let domain = sources
                .iter()
                .position(|&id| id == port.id)
                .filter(|_| port.direction == HwDirection::In)
                .ok_or_else(|| PlanError::new(&path, "expected an input clock"))?;
            if timing.phase >= timing.period {
                return Err(PlanError::new(
                    path,
                    "period must be positive and phase < period",
                ));
            }
            self.clocks.push(Clock {
                port,
                domain: DomainId(domain),
                period: timing.period,
                phase: timing.phase,
                masks: Vec::new(),
            });
        }
        for port in self.ports.values() {
            if port.direction == HwDirection::In
                && sources.contains(&port.id)
                && !doc.clocks.contains_key(port.name)
            {
                return Err(PlanError::new(
                    format!("clocks.{}", port.name),
                    "missing clock schedule",
                ));
            }
        }
        for (name, timing) in &doc.resets {
            let path = format!("resets.{name}");
            if doc.clocks.contains_key(name) {
                return Err(PlanError::new(path, "port already has a clock schedule"));
            }
            let port = self.port(&path, name)?;
            let reset = design
                .resets
                .iter()
                .find(|r| r.signal == port.id && port.direction == HwDirection::In)
                .ok_or_else(|| PlanError::new(&path, "expected an input reset"))?;
            if !(1..=MAX_TICKS).contains(&timing.ticks) {
                return Err(PlanError::new(
                    path,
                    format!("expected 1..={MAX_TICKS} reset ticks"),
                ));
            }
            self.resets.push(Reset {
                port,
                high: reset.polarity == HwResetPolarity::ActiveHigh,
                ticks: timing.ticks,
            });
            self.budget.capture += 2 * port.capture_cost();
        }
        Ok(())
    }

    fn check_initial_drives(&self, step: &schema::Step) -> Result<()> {
        for &port in self.ports.values() {
            if port.direction == HwDirection::In
                && !port.scheduled
                && !step.drive.contains_key(port.name)
                && !step.random.contains_key(port.name)
            {
                return Err(PlanError::new(
                    "steps[0]",
                    format!(
                        "undriven input {} (use explicit x bits for unknowns)",
                        port.name
                    ),
                ));
            }
        }
        Ok(())
    }

    fn input(&self, path: &str, name: &str) -> Result<Port<'d>> {
        let port = self.port(path, name)?;
        if port.direction == HwDirection::Out {
            return Err(PlanError::new(path, "cannot drive a DUT output"));
        }
        if port.scheduled {
            return Err(PlanError::new(
                path,
                "clock or reset already has a scheduled driver",
            ));
        }
        Ok(port)
    }

    fn literal(&mut self, path: &str, port: Port<'d>, literal: &schema::Literal) -> Result<Value> {
        let width = port.width;
        self.budget.bits += u64::from(width);
        if width > 1024 * 1024 || self.budget.bits > 128 * 1024 * 1024 {
            return Err(PlanError::new(path, "plan exceeds value storage budget"));
        }
        match literal {
            schema::Literal::Nat(value) if fits(width, *value) => {
                Ok(Value::from_u64(width, *value))
            }
            schema::Literal::Nat(_) => Err(PlanError::new(
                path,
                format!("integer does not fit {width} bits"),
            )),
            schema::Literal::Bool(value) if width == 1 => Ok(Value::from_u64(1, (*value).into())),
            schema::Literal::Bool(_) => {
                Err(PlanError::new(path, "booleans require a one-bit port"))
            }
            schema::Literal::Bits(bits) => {
                let value = bits.parse::<Value>().map_err(|e| PlanError::new(path, e))?;
                if value.width() != width {
                    return Err(PlanError::new(
                        path,
                        format!("expected exactly {width} bits, got {}", value.width()),
                    ));
                }
                Ok(value)
            }
        }
    }

    fn outputs(
        &mut self,
        path: &str,
        values: &BTreeMap<String, schema::Literal>,
    ) -> Result<Vec<Binding<'d>>> {
        self.bindings(path, values, true)
    }

    fn bindings(
        &mut self,
        path: &str,
        values: &BTreeMap<String, schema::Literal>,
        outputs_only: bool,
    ) -> Result<Vec<Binding<'d>>> {
        values
            .iter()
            .map(|(name, literal)| {
                let path = format!("{path}.{name}");
                let port = self.port(&path, name)?;
                if outputs_only && port.direction == HwDirection::In {
                    return Err(PlanError::new(path, "expected a DUT output or inout"));
                }
                Ok(Binding {
                    port,
                    value: self.literal(&path, port, literal)?,
                })
            })
            .collect()
    }

    fn step(&mut self, path: &str, step: &schema::Step) -> Result<Step<'d>> {
        let (limit, completion) = match (step.ticks, &step.wait, &step.handshake) {
            (ticks, None, None) => {
                if ticks.is_none()
                    && step.drive.is_empty()
                    && step.random.is_empty()
                    && step.expect.is_empty()
                {
                    return Err(PlanError::new(
                        path,
                        "empty step, specify ticks for an intentional delay",
                    ));
                }
                (ticks.unwrap_or(1), Completion::LastTick)
            }
            (None, Some(wait), None) => {
                if wait.until.is_empty() {
                    return Err(PlanError::new(
                        path,
                        "wait.until requires at least one output",
                    ));
                }
                let until = self.outputs(&format!("{path}.wait.until"), &wait.until)?;
                (wait.timeout, Completion::Until(until))
            }
            (None, None, Some(h)) => {
                let path = format!("{path}.handshake");
                let clock = self.clock(&path, &h.clock)?;
                let valid = self.port(&path, &h.valid)?;
                let ready = self.port(&path, &h.ready)?;
                if valid.control || ready.control {
                    return Err(PlanError::new(
                        path,
                        "a clock or reset cannot be a handshake signal",
                    ));
                }
                if valid.width != 1
                    || ready.width != 1
                    || !matches!(
                        (valid.direction, ready.direction),
                        (HwDirection::In, HwDirection::Out) | (HwDirection::Out, HwDirection::In)
                    )
                {
                    return Err(PlanError::new(
                        path,
                        "valid and ready must be one-bit ports in opposite directions",
                    ));
                }
                (
                    h.timeout,
                    Completion::Handshake {
                        clock,
                        valid,
                        ready,
                    },
                )
            }
            _ => {
                return Err(PlanError::new(
                    path,
                    "ticks, wait and handshake are mutually exclusive",
                ));
            }
        };
        if limit == 0 || step.repeat == 0 {
            return Err(PlanError::new(
                path,
                "ticks, timeout and repeat must be positive",
            ));
        }
        let ticks = limit.saturating_mul(step.repeat);
        self.budget.ticks = self.budget.ticks.saturating_add(ticks);
        if self.budget.ticks > MAX_TICKS {
            return Err(PlanError::new(
                path,
                format!("worst-case schedule exceeds {MAX_TICKS} ticks"),
            ));
        }
        let mut drive = Vec::new();
        let mut random = Vec::new();
        for (name, literal) in &step.drive {
            let path = format!("{path}.drive.{name}");
            let port = self.input(&path, name)?;
            drive.push(Binding {
                port,
                value: self.literal(&path, port, literal)?,
            });
            self.budget.capture += step.repeat * port.capture_cost();
        }
        for (name, range) in &step.random {
            let path = format!("{path}.random.{name}");
            let port = self.input(&path, name)?;
            if step.drive.contains_key(name) {
                return Err(PlanError::new(
                    path,
                    "conflicting drive and random assignments",
                ));
            }
            if range.min > range.max || !fits(port.width, range.max) {
                return Err(PlanError::new(
                    path,
                    format!("expected min <= max within {} bits", port.width),
                ));
            }
            random.push(Random {
                port,
                min: range.min,
                max: range.max,
                hold: range.hold,
            });
            self.budget.capture +=
                if range.hold { step.repeat } else { ticks } * port.capture_cost();
        }
        let expect = self.outputs(&format!("{path}.expect"), &step.expect)?;
        self.budget.capture += step.repeat
            * match &completion {
                Completion::LastTick => 0,
                Completion::Handshake { valid, ready, .. } => {
                    128 + valid.capture_cost().max(ready.capture_cost())
                }
                Completion::Until(checks) => checks.iter().map(|c| c.port.capture_cost()).sum(),
            };
        let conditions = match &completion {
            Completion::Until(bindings) => bindings
                .iter()
                .map(|b| b.port.width.div_ceil(64) as usize)
                .sum(),
            _ => 1,
        };
        let random_cost: usize = random
            .iter()
            .map(|r| r.port.width.div_ceil(64) as usize)
            .sum();
        self.budget.charge(
            path,
            ticks,
            self.clocks.len() + self.resets.len() + conditions + random_cost,
        )?;
        self.budget.charge(
            path,
            step.repeat,
            drive
                .iter()
                .chain(&expect)
                .map(|b| b.port.width.div_ceil(64) as usize)
                .sum(),
        )?;
        self.budget.capture += ticks
            * (128
                + self
                    .clocks
                    .iter()
                    .map(|c| 64 + c.port.name.len() as u64)
                    .sum::<u64>());
        self.budget.capture += step.repeat
            * expect
                .iter()
                .map(|check| check.port.capture_cost())
                .sum::<u64>();
        Ok(Step {
            drive,
            random,
            expect,
            repeat: step.repeat,
            limit,
            completion,
        })
    }
}

fn fits(width: u32, value: u64) -> bool {
    width >= 64 || value < (1u64 << width)
}
