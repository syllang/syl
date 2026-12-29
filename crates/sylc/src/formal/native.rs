//! A counterexample is useful only when the reference simulator reaches the
//! intended assertion. Stop at the first failure, before register updates.
use super::{Result, io_error, plan::Environment, replay::mismatch, witness::Step};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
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
}

impl Failure {
    fn new(design: &SimDesign, observed: &AssertionFailure) -> Self {
        let id = design.assertion(observed.assert_id).source.instance;
        let template = design.instances[id.0].template;
        Self {
            cycle: observed.cycle,
            path: observed.path.clone(),
            message: observed.message.clone(),
            module: design.families[template.0].module.join("."),
            byte_start: observed.span.start,
            byte_end: observed.span.end,
        }
    }
}

pub(super) struct Run {
    pub failure: AssertionFailure,
    pub observed: Failure,
    pub ports: BTreeMap<String, String>,
    pub vcd: Option<String>,
}

pub(super) fn first_failure(
    design: &SimDesign,
    env: &Environment,
    steps: &[Step],
    record_vcd: Option<&syl_session::AnalysisSnapshot>,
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
        .map(|snapshot| {
            let output = crate::trace::with_provenance(Vec::new(), snapshot, design)?;
            VcdWriter::new(output, design)
        })
        .transpose()
        .map_err(io_error)?;
    let mut stalled = BTreeMap::new();
    for (index, step) in steps.iter().enumerate() {
        for (port, bits) in &step.drive {
            let value = bits.parse().map_err(|e| mismatch(Span::default(), e))?;
            sim.drive_named(port, value).map_err(runtime)?;
        }
        sim.eval_comb().map_err(runtime)?;
        if index >= env.reset_cycles() as usize {
            check_assumptions(&sim, env, &mut stalled)?;
        }
        let time = index as u64 * 3;
        if let Some(w) = &mut vcd {
            w.sample(time, &sim).map_err(io_error)?;
        }
        let result = sim.step_clocks(&[ClockEvent::Rising(clock)]);
        if let Some(w) = &mut vcd {
            w.sample(time + 1, &sim).map_err(io_error)?;
        }
        match result {
            Ok(()) => {}
            Err(RuntimeError::Assertion(failure)) => {
                let observed = Failure::new(design, &failure);
                let ports = design
                    .top_ports()
                    .iter()
                    .map(|p| (p.name.clone(), sim.read(p.signal).to_binary()))
                    .collect();
                let vcd = vcd
                    .map(|w| {
                        let bytes = w.finish().map_err(io_error)?;
                        String::from_utf8(bytes).map_err(io_error)
                    })
                    .transpose()?;
                return Ok(Run {
                    failure,
                    observed,
                    ports,
                    vcd,
                });
            }
            Err(other) => return Err(runtime(other)),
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
