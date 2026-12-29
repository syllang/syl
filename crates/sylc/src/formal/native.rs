//! A counterexample is useful only when the reference simulator reaches the
//! intended assertion. Stop at the first failure, before register updates.
use super::{
    Result, io_error,
    plan::Environment,
    properties::{Monitor, Properties},
    replay::mismatch,
    witness::Step,
};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, io::Write};
use syl_sim::{
    AssertionFailure, ClockEvent, Logic, RuntimeError, SimDesign, Simulator, Value, VcdWriter,
};
use syl_span::Span;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Failure {
    pub cycle: u64,
    pub path: String,
    pub message: String,
    pub module: String,
    pub byte_start: usize,
    pub byte_end: usize,
    #[serde(
        default,
        deserialize_with = "super::schema::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub properties_sha256: Option<String>,
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "cycle {}, {}: {}", self.cycle, self.path, self.message)
    }
}

impl Failure {
    fn new(
        design: &SimDesign,
        observed: &AssertionFailure,
        properties: Option<&Properties>,
    ) -> Self {
        let id = design.assertion(observed.assert_id).source.instance;
        let template = design.instances[id.0].template;
        Self {
            cycle: observed.cycle,
            path: observed.path.clone(),
            message: observed.message.clone(),
            module: design.families[template.0].module.join("."),
            byte_start: observed.span.start,
            byte_end: observed.span.end,
            properties_sha256: properties.map(|p| p.properties_sha256.clone()),
        }
    }
}

pub(super) struct Run {
    pub failure: Option<AssertionFailure>,
    pub observed: Failure,
    pub ports: BTreeMap<String, String>,
}

impl Run {
    pub fn span(&self) -> Span {
        self.failure.as_ref().map_or(Span::default(), |f| f.span)
    }
}

pub(super) fn first_failure(
    design: &SimDesign,
    env: &Environment,
    steps: &[Step],
    record_vcd: Option<&mut dyn Write>,
    properties: Option<&Properties>,
) -> Result<Run> {
    let runtime =
        |e: RuntimeError| mismatch(Span::default(), format!("native simulation failed: {e}"));
    let mut sim = Simulator::new(design);
    sim.set_log_sink(|_| {});
    sim.strict_unique = true;
    let clock = sim.clock(&env.clock).map_err(runtime)?;
    sim.drive_named(&env.clock, Value::zero(1))
        .map_err(runtime)?;
    let mut vcd = record_vcd
        .map(|output| VcdWriter::new(output, design))
        .transpose()
        .map_err(io_error)?;
    let mut monitor = properties.map(Monitor::new);
    let mut stalled = BTreeMap::new();
    for (index, step) in steps.iter().enumerate() {
        for (port, bits) in &step.drive {
            let value = bits.parse().map_err(|e| mismatch(Span::default(), e))?;
            sim.drive_named(port, value).map_err(runtime)?;
        }
        sim.eval_comb().map_err(runtime)?;
        let mut host_failure = None;
        if index >= env.reset_cycles() as usize {
            check_assumptions(&sim, env, &mut stalled)?;
            if let Some(monitor) = &mut monitor {
                host_failure = monitor.sample(&sim)?;
            }
        }
        let time = index as u64 * 3;
        if let Some(w) = &mut vcd {
            w.sample(time, &sim).map_err(io_error)?;
        }
        let result = if let Some(observed) = host_failure {
            // Show the failing edge in a VCD without committing the DUT state.
            sim.drive_named(&env.clock, Value::from_u64(1, 1))
                .map_err(runtime)?;
            Some((observed, None))
        } else {
            match sim.step_clocks(&[ClockEvent::Rising(clock)]) {
                Ok(()) => None,
                Err(RuntimeError::Assertion(failure)) => {
                    Some((Failure::new(design, &failure, properties), Some(failure)))
                }
                Err(other) => return Err(runtime(other)),
            }
        };
        if let Some(w) = &mut vcd {
            w.sample(time + 1, &sim).map_err(io_error)?;
        }
        if let Some((observed, failure)) = result {
            let ports = design
                .top_ports()
                .iter()
                .map(|p| (p.name.clone(), sim.read(p.signal).to_binary()))
                .collect();
            if let Some(writer) = vcd {
                writer.finish().map_err(io_error)?;
            }
            return Ok(Run {
                failure,
                observed,
                ports,
            });
        }
        sim.step_clocks(&[ClockEvent::Falling(clock)])
            .map_err(runtime)?;
        if let Some(w) = &mut vcd {
            w.sample(time + 2, &sim).map_err(io_error)?;
        }
    }
    Err(mismatch(
        Span::default(),
        "witness did not reproduce an assertion failure in four-state simulation",
    ))
}

fn check_assumptions<'a>(
    sim: &Simulator,
    env: &'a Environment,
    stalled: &mut BTreeMap<&'a str, Value>,
) -> Result<()> {
    for stream in &env.hold_valid_and_payload_after_stall {
        let read = |field| {
            sim.read_named(&format!("{stream}_{field}"))
                .map_err(|err| mismatch(Span::default(), err.to_string()))
        };
        let valid = read("valid")?.truth() == Logic::One;
        let payload = read("payload")?;
        if let Some(last) = stalled.remove(stream.as_str())
            && (!valid || *payload != last)
        {
            return Err(mismatch(
                Span::default(),
                format!(
                    "cycle {} violates the {stream} hold assumption",
                    sim.cycle() + 1
                ),
            ));
        }
        if valid {
            match read("ready")?.truth() {
                Logic::One => {}
                Logic::Zero => {
                    stalled.insert(stream, payload.clone());
                }
                _ => {
                    return Err(mismatch(
                        Span::default(),
                        format!("unknown ready on {stream} at cycle {}", sim.cycle() + 1),
                    ));
                }
            }
        }
    }
    Ok(())
}
