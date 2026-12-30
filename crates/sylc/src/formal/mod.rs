//! Formal verification uses the usual analysis snapshot, SystemVerilog backend
//! and concrete simulation design. It does not reparse Syl or accept raw SV.
pub(crate) mod args;
mod eligibility;
mod engine;
mod evidence;
mod harness;
mod memory;
mod native;
mod plan;
mod properties;
mod replay;
mod schema;
mod witness;

pub(crate) use replay::{WitnessInfo, verify as verify_witness};

use crate::{
    cli_error,
    output::{write_outputs, write_stdout},
    project::{Analysis, missing_graph},
};
use plan::{Goal, Mode, Plan};
use serde::Serialize;
use std::{
    fmt::Write,
    fs, io,
    path::{Path, PathBuf},
};
use syl_emit::{EmitOptions, SystemVerilogBackend};
use syl_sim::SimDesign;
use syl_span::{Diagnostic, Span};

pub(crate) const MAX_PROPERTY_BYTES: usize = 64 * 1024;

type Result<T> = std::result::Result<T, Box<Diagnostic>>;

fn invalid(message: impl Into<String>) -> Box<Diagnostic> {
    cli_error("E_FORMAL", message)
}

fn io_error(err: impl ToString) -> Box<Diagnostic> {
    cli_error("E_IO", err.to_string())
}

#[derive(Serialize)]
struct Report<'a> {
    schema_version: u8,
    engine: &'static str,
    initial_state: &'static str,
    #[serde(flatten)]
    plan: &'a Plan,
    #[serde(flatten)]
    outcome: &'a engine::Outcome,
    #[serde(skip_serializing_if = "Option::is_none")]
    native_replay: Option<replay::Verification>,
}

pub(super) fn run(analysis: &Analysis, command: &args::Command) -> Result<()> {
    let hwir = analysis.snapshot.hwir().ok_or_else(missing_graph)?;
    let target = command.target();
    let target =
        crate::instance::Concrete::select(analysis, target.top.as_deref(), &target.params)?;
    let top = target.top()?;
    let selected = hwir
        .select_top(top)
        .map_err(|err| invalid(err.to_string()))?;
    // Preserve dotted assertion paths, resolving a short Syl name to
    // the exact module name understood by the native simulator.
    let sim_top = if top.contains('.') {
        top
    } else {
        selected.top().name()
    };
    let design = &SimDesign::from_hwir_with_images(hwir, sim_top, &target.parameters, |d| {
        analysis.read_image(d)
    })
    .map_err(|e| analysis.load_error(e))?;
    let (options, mode, goal) = match command {
        args::Command::Prove(p) => (
            &p.options,
            if p.bmc { Mode::Bmc } else { Mode::Prove },
            None,
        ),
        args::Command::Cover(c) => (&c.options, Mode::Cover, Goal::resolve(c, design)?),
        args::Command::Replay(args) => return replay::run(args, design, analysis),
    };
    let bundle = SystemVerilogBackend::new()
        .emit_top_files_with_options(
            hwir,
            top,
            &EmitOptions::new().with_source_comments(true),
            None,
        )
        .map_err(|err| cli_error("E_EMIT", err.to_string()))?;
    let (plan, sv) = Plan::resolve(options, mode, goal, design, &bundle)?;
    let dir = new_directory(options.out_dir.as_deref(), &plan)?;
    let protected: Vec<_> = analysis.protected().collect();
    let harness = plan.harness(design);
    let job = engine::Job::prepare(&plan, &dir);
    let script = plan.script(job.as_ref().is_ok_and(|job| job.legacy_sby));
    let mut inputs = vec![
        (dir.join("design.sv"), sv.as_str()),
        (dir.join("harness.sv"), harness.sv.as_str()),
        (dir.join("formal.sby"), script.as_str()),
    ];
    if let Some(properties) = &plan.properties {
        inputs.push((dir.join("properties.json"), properties.canonical.as_str()));
    }
    write_outputs(inputs, protected.iter().copied())?;
    let mut outcome = match job {
        Ok(job) => job.run(design, &harness),
        Err(outcome) => outcome,
    };
    let mut span = Span::default();
    let mut native_replay = None;
    let mut files = Vec::new();
    if outcome.status == engine::Status::Failed {
        native_replay = Some(match replay::capture(design, &plan, &dir, &sv, &harness) {
            Ok(captured) => {
                files.push((dir.join("counterexample.json"), captured.counterexample));
                files.push((dir.join("stimulus.json"), captured.stimulus));
                span = captured.span;
                outcome.message = captured.message;
                captured.verification
            }
            Err(err) => {
                outcome
                    .message
                    .push_str(&format!(". Native replay unavailable: {}", err.message));
                replay::Verification::Unavailable {
                    message: err.message,
                }
            }
        });
    }
    let report = Report {
        schema_version: 1,
        engine: "smtbmc",
        initial_state: "symbolic_uninitialized_storage",
        plan: &plan,
        outcome: &outcome,
        native_replay,
    };
    files.push((dir.join("result.json"), pretty_json(&report)?));
    write_outputs(
        files
            .iter()
            .map(|(path, text)| (path.clone(), text.as_str()))
            .collect(),
        protected.into_iter(),
    )?;

    let mut stdout = String::new();
    if options.target.json {
        let mut value = serde_json::to_value(report).map_err(io_error)?;
        value["out_dir"] = dir.display().to_string().into();
        writeln!(stdout, "{value}").unwrap();
    } else {
        let env = &plan.environment;
        writeln!(
            stdout,
            "{} {} (clock {}, depth {}, {} assertions)",
            plan.mode.name(),
            plan.top,
            env.clock,
            plan.depth,
            plan.assertions.len()
        )
        .unwrap();
        writeln!(stdout, "uninitialized storage is symbolic").unwrap();
        if let Some(r) = &env.synchronous_reset {
            let level = if r.active_high { "high" } else { "low" };
            writeln!(
                stdout,
                "reset {} active {level} for {} cycles, then released",
                r.port, r.cycles
            )
            .unwrap();
        }
        if env.hold_valid_and_payload_after_stall.is_empty() {
            writeln!(stdout, "no Stream assumptions").unwrap();
        }
        if let Some(p) = &plan.properties {
            writeln!(
                stdout,
                "{} host assumptions, see properties.json",
                p.assumptions()
            )
            .unwrap();
        }
        for stream in &env.hold_valid_and_payload_after_stall {
            writeln!(
                stdout,
                "assume {stream} holds valid and payload after a stall"
            )
            .unwrap();
        }
        if let Some(bits) = outcome.unspecified_initial_memory_bits {
            writeln!(
                stdout,
                "cover witness leaves {bits} initial memory bits unspecified"
            )
            .unwrap();
        }
        writeln!(stdout, "{}\nartifacts {}", outcome.message, dir.display()).unwrap();
    }
    write_stdout(&stdout)?;
    if let Some(code) = outcome.status.error_code() {
        return Err(Box::new(
            Diagnostic::new(span, format!("{} ({})", outcome.message, dir.display()))
                .with_code(code)
                .with_source("sylc"),
        ));
    }
    Ok(())
}

fn pretty_json<T: Serialize>(value: &T) -> Result<String> {
    let mut json = serde_json::to_string_pretty(value).map_err(io_error)?;
    json.push('\n');
    Ok(json)
}

/// Never pass a reused tree to SBY. In particular, no stale PASS files,
/// redirected log writes, or recursive directory removal via sby -f.
fn new_directory(requested: Option<&Path>, plan: &Plan) -> Result<PathBuf> {
    if let Some(path) = requested {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(io_error)?;
        }
        fs::create_dir(path).map_err(|e| {
            io_error(format!(
                "--out-dir must be a new directory ({}): {e}",
                path.display()
            ))
        })?;
        return Ok(path.to_owned());
    }
    let root = Path::new("target/syl-formal");
    fs::create_dir_all(root).map_err(io_error)?;
    for index in 0u64.. {
        let path = root.join(format!("{}-{}-{index}", plan.module, plan.mode.name()));
        match fs::create_dir(&path) {
            Ok(()) => return Ok(path),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(io_error(e)),
        }
    }
    unreachable!()
}
