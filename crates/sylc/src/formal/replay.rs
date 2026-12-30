//! A self-contained regression includes the solver inputs, reset policy,
//! assumptions, bound parameters and the exact expected native failure.
use super::{
    Result,
    args::ReplayOptions,
    evidence, io_error,
    native::{self, Failure},
    plan::{self, Environment, Plan},
    pretty_json,
    properties::{Document, Properties},
    witness::Trace,
};
use crate::{
    cli_error,
    output::{write_outputs, write_stdout},
    project::Analysis,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs,
    io::{Read, Write},
    path::Path,
};
use syl_sim::{AssertionFailure, SimDesign};
use syl_span::{Diagnostic, Span};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Counterexample {
    schema_version: u32,
    top: String,
    #[serde(deserialize_with = "super::schema::parameters")]
    parameters: BTreeMap<String, serde_json::Value>,
    #[serde(deserialize_with = "super::schema::object")]
    environment: Environment,
    #[serde(
        default,
        deserialize_with = "document",
        skip_serializing_if = "Option::is_none"
    )]
    properties: Option<Document>,
    #[serde(deserialize_with = "super::schema::object")]
    expected: Failure,
    #[serde(deserialize_with = "super::schema::object")]
    witness: Trace,
}

fn document<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> std::result::Result<Option<Document>, D::Error> {
    super::schema::object(d).map(Some)
}

#[derive(Serialize)]
pub(super) struct Observation {
    failure: Failure,
    sampled_ports: BTreeMap<String, String>,
    witness_steps: usize,
    stimulus_steps: usize,
    ignored_symbolic_drivers: usize,
}

impl Observation {
    fn new(run: native::Run, witness_steps: usize, trace: &Trace) -> Self {
        Self {
            stimulus_steps: run.observed.cycle as usize,
            failure: run.observed,
            sampled_ports: run.ports,
            witness_steps,
            ignored_symbolic_drivers: trace.symbolic_internal_count(),
        }
    }
}

#[derive(Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub(super) enum Verification {
    Reproduced {
        #[serde(flatten)]
        observation: Observation,
        counterexample: &'static str,
        stimulus: &'static str,
    },
    Unavailable {
        message: String,
    },
}

pub(super) struct Capture {
    pub verification: Verification,
    pub message: String,
    pub span: Span,
    pub counterexample: String,
    pub stimulus: String,
}

pub(super) fn invalid(message: impl Into<String>) -> Box<Diagnostic> {
    cli_error("E_REPLAY_INPUT", message)
}

pub(super) fn mismatch(span: Span, message: impl Into<String>) -> Box<Diagnostic> {
    Box::new(
        Diagnostic::new(span, message)
            .with_code("E_REPLAY_MISMATCH")
            .with_source("sylc"),
    )
}

pub(super) fn capture(
    design: &SimDesign,
    plan: &Plan,
    dir: &Path,
    sv: &str,
    harness: &super::harness::Harness,
) -> Result<Capture> {
    let witness = Trace::read(&dir.join(plan.mode.witness()))
        .map_err(|err| invalid(format!("invalid SMTBMC witness: {err}")))?;
    let mut steps = witness.decode(design, &plan.environment)?;
    let run = native::first_failure(
        design,
        &plan.environment,
        &steps,
        None,
        plan.properties.as_ref(),
    )?;
    if run.observed.cycle > u64::from(plan.depth) {
        return Err(mismatch(
            run.span(),
            "native failure beyond the bounded prefix",
        ));
    }
    let log = fs::read_to_string(dir.join(plan.mode.base_log())).map_err(io_error)?;
    if plan.properties.is_some() && evidence::first_failure_step(&log) != Some(run.observed.cycle) {
        return Err(mismatch(
            run.span(),
            "native failure does not match the first failing step in SBY",
        ));
    }
    match &run.failure {
        Some(failure) => evidence::verify_dut(design, sv, dir, &log, failure)?,
        None => evidence::verify_property(harness, &log, &run.observed)?,
    }
    let span = run.span();
    let message = format!(
        "{}. Reproduced natively. See counterexample.json and stimulus.json",
        run.observed
    );
    let observation = Observation::new(run, steps.len(), &witness);
    let counterexample = Counterexample {
        schema_version: 1,
        top: plan.top.clone(),
        parameters: plan.parameters.clone(),
        environment: plan.environment.clone(),
        properties: plan.properties.as_ref().map(|p| p.document.clone()),
        expected: observation.failure.clone(),
        witness,
    };
    steps.truncate(observation.stimulus_steps);
    Ok(Capture {
        verification: Verification::Reproduced {
            observation,
            counterexample: "counterexample.json",
            stimulus: "stimulus.json",
        },
        span,
        message,
        counterexample: pretty_json(&counterexample)?,
        stimulus: pretty_json(&steps)?,
    })
}

pub(super) fn run(args: &ReplayOptions, design: &SimDesign, analysis: &Analysis) -> Result<()> {
    let result = reproduce(args, design, analysis);
    if args.target.json {
        let mut value = match &result {
            Ok(observation) => {
                let mut value = serde_json::to_value(observation).map_err(io_error)?;
                value["status"] = "reproduced".into();
                value
            }
            Err(diagnostic) => {
                let status = match diagnostic.code.as_deref() {
                    Some("E_REPLAY_MISMATCH") => "mismatch",
                    Some("E_REPLAY_INPUT") => "invalid",
                    _ => "error",
                };
                serde_json::json!({"status":status, "message":diagnostic.message})
            }
        };
        value["schema_version"] = 1.into();
        value["mode"] = "replay".into();
        value["top"] = args.target.name(design).into();
        write_stdout(&format!("{value}\n"))?;
    } else if let Ok(observation) = &result {
        let failure = &observation.failure;
        write_stdout(&format!(
            "reproduced cycle {}, {}: {}\nshortest failing prefix {} of {} witness steps\n",
            failure.cycle,
            failure.path,
            failure.message,
            observation.stimulus_steps,
            observation.witness_steps
        ))?;
    }
    result.map(|_| ())
}

fn reproduce(args: &ReplayOptions, design: &SimDesign, analysis: &Analysis) -> Result<Observation> {
    let mut vcd = Vec::new();
    let record = args.vcd.as_ref().map(|_| &mut vcd as &mut dyn Write);
    let file = fs::File::open(&args.witness)
        .map_err(|e| invalid(format!("{}: {e}", args.witness.display())))?;
    let Verified {
        observation, steps, ..
    } = verify(
        file,
        args.target.name(design),
        design,
        &analysis.snapshot,
        record,
    )?;
    let mut outputs = Vec::new();
    let json;
    if let Some(path) = &args.stimulus_out {
        json = pretty_json(&steps)?;
        outputs.push((path.clone(), json.as_str()));
    }
    if let Some(path) = &args.vcd {
        outputs.push((path.clone(), std::str::from_utf8(&vcd).map_err(io_error)?));
    }
    if !outputs.is_empty() {
        write_outputs(
            outputs,
            analysis.protected().chain([args.witness.as_path()]),
        )?;
    }
    Ok(observation)
}

/// A witness records a finite set of choices, not the original solver bound
/// or its result. Internal choices are never injected into the reference run.
#[derive(Serialize)]
pub(crate) struct WitnessInfo {
    environment: Environment,
    witness_steps: usize,
    ignored_symbolic_drivers: usize,
    ignored_initial_bits: u64,
}

pub(crate) struct Verified {
    pub failure: Option<AssertionFailure>,
    pub info: WitnessInfo,
    observation: Observation,
    steps: Vec<super::witness::Step>,
}

/// Verify before publishing any recorded bytes. The caller chooses whether
/// to buffer the waveform for export or stream it into a digest.
pub(crate) fn verify(
    file: impl Read,
    top: &str,
    design: &SimDesign,
    snapshot: &syl_session::AnalysisSnapshot,
    record: Option<&mut dyn Write>,
) -> Result<Verified> {
    let case: Counterexample = super::schema::read(file)
        .map_err(|e| invalid(format!("expected a Syl counterexample.json: {e}")))?;
    if case.schema_version != 1 {
        return Err(invalid(format!(
            "unsupported counterexample schema version {}",
            case.schema_version
        )));
    }
    if case.top != top || case.parameters != plan::parameters(design)? {
        return Err(invalid(
            "counterexample top or parameters do not match the selected design",
        ));
    }
    let env = &case.environment;
    let actual = Environment::resolve(
        design,
        Some(env.reset_cycles()),
        &env.hold_valid_and_payload_after_stall,
    )
    .map_err(|err| invalid(err.message))?;
    if *env != actual {
        return Err(invalid(
            "counterexample clock, reset or assumptions do not match the design",
        ));
    }
    let properties = case
        .properties
        .map(|doc| Properties::bind(doc, design, env))
        .transpose()
        .map_err(|err| invalid(err.message))?;
    if case.expected.properties_sha256.as_ref() != properties.as_ref().map(|p| &p.properties_sha256)
    {
        return Err(invalid(
            "counterexample property document does not match properties_sha256",
        ));
    }
    let mut steps = case.witness.decode(design, env)?;
    let record = record
        .map(|writer| crate::trace::with_provenance(writer, snapshot, design))
        .transpose()
        .map_err(io_error)?;
    let run = native::first_failure(design, env, &steps, record, properties.as_ref())?;
    if run.observed != case.expected {
        return Err(mismatch(
            run.span(),
            format!(
                "expected cycle {}, {}: {} ({} bytes {}..{}), observed {} ({} bytes {}..{})",
                case.expected.cycle,
                case.expected.path,
                case.expected.message,
                case.expected.module,
                case.expected.byte_start,
                case.expected.byte_end,
                run.observed,
                run.observed.module,
                run.observed.byte_start,
                run.observed.byte_end,
            ),
        ));
    }
    let witness_steps = steps.len();
    // Deterministic simulation stops at the first violation. No proper prefix
    // can contain the expected failure, so there is no quadratic prefix search.
    steps.truncate(run.observed.cycle as usize);
    Ok(Verified {
        failure: run.failure.clone(),
        info: WitnessInfo {
            environment: case.environment,
            witness_steps,
            ignored_symbolic_drivers: case.witness.symbolic_internal_count(),
            ignored_initial_bits: case.witness.initial_bits(),
        },
        observation: Observation::new(run, witness_steps, &case.witness),
        steps,
    })
}
