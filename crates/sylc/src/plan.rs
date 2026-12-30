//! CLI transport for a native test plan. Scheduling and verdicts live in
//! syl_sim so embedding applications use the same runner and replay checks.
use crate::{
    cli::TestOptions,
    cli_error, output,
    project::{Analysis, missing_graph},
};
use clap::Args;
use serde::Serialize;
use std::{
    fmt::Write as _,
    fs::File,
    io::{self, Read, Write},
    path::{Path, PathBuf},
};
use syl_sim::bench::{MAX_PLAN_BYTES, ObservedReport, RunOptions, TestPlan};
use syl_span::Diagnostic;

type Result<T> = std::result::Result<T, Box<Diagnostic>>;

#[derive(Debug, PartialEq, Eq, Args)]
#[command(group(clap::ArgGroup::new("capture").args(["replay", "case_out"]).multiple(true)))]
pub(crate) struct PlanArgs {
    /// Run a version 1 JSON test plan (see examples/verification/skid_test.json).
    /// With --instance, require the same top and effective parameter values.
    #[arg(long, value_name = "FILE", conflicts_with_all = ["cycles", "reset_cycles", "filter"])]
    pub plan: Option<PathBuf>,
    /// Override the test plan's random seed.
    #[arg(long, requires = "plan")]
    pub seed: Option<u64>,
    /// Export concrete steps for sim --stimulus. Plan-only verdicts require --plan.
    #[arg(long, requires = "plan", value_name = "FILE")]
    pub replay: Option<PathBuf>,
    /// Save a versioned test case with design inputs, seed and expected failure.
    #[arg(long, requires = "plan", value_name = "FILE")]
    pub case_out: Option<PathBuf>,
    /// Shrink a concrete failing replay while preserving the first mismatch or assertion.
    #[arg(long, requires = "capture")]
    pub minimize: bool,
    /// Write the replay waveform only on failure, through the failing sample.
    #[arg(long, requires = "plan", value_name = "FILE")]
    pub failure_vcd: Option<PathBuf>,
}

pub(super) fn run(analysis: &Analysis, options: &TestOptions, path: &Path) -> Result<()> {
    let args = &options.bench;
    let mut bytes = Vec::new();
    File::open(path)
        .and_then(|f| f.take(MAX_PLAN_BYTES as u64 + 1).read_to_end(&mut bytes))
        .map_err(|e| cli_error("E_IO", format!("cannot read {}: {e}", path.display())))?;
    let error = |e| cli_error("E_TEST_PLAN", format!("{}: {e}", path.display()));
    let plan = TestPlan::parse(&bytes).map_err(error)?;
    let hwir = analysis.snapshot.hwir().ok_or_else(missing_graph)?;
    if let Some(saved) = analysis.concrete_instance()? {
        verify_selection(analysis, &plan, saved, path)?;
    } else {
        analysis.validate_resources(plan.top())?;
        analysis.specialize_overrides(Some(plan.top()), plan.parameters(), "E_SIM")?;
    }
    // Keep the plan's own top spelling and explicit choices for binding and case export.
    let design = plan
        .design_with_images(hwir, |d| analysis.read_image(d))
        .map_err(|e| analysis.load_error(e))?;
    let bench = plan.compile(&design).map_err(error)?;
    let run_options = RunOptions {
        seed: args.seed,
        capture: args.replay.is_some() || args.case_out.is_some(),
        minimize: args.minimize,
    };
    let mut vcd = WaveBuffer::default();
    let writer: Option<&mut dyn Write> = if args.failure_vcd.is_some() {
        Some(
            crate::trace::with_provenance(&mut vcd, &analysis.snapshot, &design)
                .map_err(crate::project_error_io)?,
        )
    } else {
        None
    };
    let mut outcome = bench.run_observed(run_options, writer).map_err(error)?;
    let report = &mut outcome.report;
    let mut outputs = Vec::new();
    let replay;
    if let Some(file) = &args.replay {
        replay = json(&report.stimulus)?;
        outputs.push((file.clone(), Some(replay.as_str())));
    }
    let case;
    if let Some(file) = &args.case_out {
        case = crate::case::export(analysis, &design, &plan, bytes, report)?;
        outputs.push((file.clone(), Some(case.as_str())));
    }
    if let Some(file) = &args.failure_vcd {
        let text = std::str::from_utf8(&vcd.0).map_err(|e| cli_error("E_IO", e.to_string()))?;
        outputs.push((file.clone(), report.failure.is_some().then_some(text)));
    }
    if !outputs.is_empty() {
        output::write_conditional_outputs(
            outputs,
            analysis.protected().chain([path]),
            "--replay, --case-out and --failure-vcd require different destinations",
        )?;
    }

    let result = if options.json {
        json(&outcome)?
    } else {
        human(&outcome)
    };
    output::write_stdout(&result)?;
    let report = outcome.report;
    if let Some(f) = report.failure {
        let message = format!(
            "{} step {} iteration {} tick {} ({}): {}",
            report.top, f.step, f.iteration, f.tick, f.phase, f.message
        );
        return Err(Box::new(
            Diagnostic::new(f.span.unwrap_or_default(), message)
                .with_code(f.code)
                .with_source("sylc"),
        ));
    }
    Ok(())
}

/// The project has already verified the saved instance and its resource pins.
/// Use the plan's own defaults, even if the saved instance overrides them.
fn verify_selection(
    analysis: &Analysis,
    plan: &TestPlan,
    saved: &syl_session::instance::Instance,
    path: &Path,
) -> Result<()> {
    let hwir = analysis.snapshot.hwir().ok_or_else(missing_graph)?;
    let selected = hwir
        .select_top(plan.top())
        .map_err(|e| cli_error("E_SIM", e.to_string()))?;
    let mismatch =
        |message: String| cli_error("E_TEST_PLAN", format!("{}: {message}", path.display()));
    // HWIR names are unique within this verified snapshot, including when
    // two different modules share a Syl short name.
    if selected.top().name() != saved.module() {
        return Err(mismatch(format!(
            "plan top {} differs from saved instance top {}",
            plan.top(),
            saved.top()
        )));
    }
    let effective = analysis.specialize_selected(plan.top(), plan.parameters(), "E_SIM")?;
    if &effective != saved.parameters() {
        let show = |values: &syl_session::hardware::Bindings| {
            values
                .iter()
                .map(|(name, value)| match value {
                    syl_session::hardware::ParamValue::Nat(n) => format!("{name}={n}"),
                    syl_session::hardware::ParamValue::Bool(b) => format!("{name}={b}"),
                })
                .collect::<Vec<_>>()
                .join(", ")
        };
        return Err(mismatch(format!(
            "effective plan parameters ({}) differ from saved instance {} ({})",
            show(&effective),
            saved.top(),
            show(saved.parameters())
        )));
    }
    Ok(())
}

fn json(value: &impl Serialize) -> Result<String> {
    let mut text = serde_json::to_string(value).map_err(|e| cli_error("E_IO", e.to_string()))?;
    text.push('\n');
    Ok(text)
}

fn human(outcome: &ObservedReport) -> String {
    let report = &outcome.report;
    let mut text = String::new();
    for log in &report.logs {
        writeln!(text, "{log}").unwrap();
    }
    if report.omitted_logs != 0 {
        writeln!(text, "{} log lines omitted", report.omitted_logs).unwrap();
    }
    writeln!(
        text,
        "{} {} seed={} ticks={} cycles={} checks={} assertions={}",
        report.status,
        report.top,
        report.seed,
        report.ticks,
        report.cycles,
        report.checks,
        report.assertions
    )
    .unwrap();
    for (name, hits) in &report.monitors {
        writeln!(text, "monitor {name} hits={hits}").unwrap();
    }
    for (name, stats) in &report.scoreboards {
        writeln!(
            text,
            "scoreboard {name} matched={} expected={} observed={}",
            stats.matched, stats.expected, stats.observed
        )
        .unwrap();
    }
    for (name, bin) in &report.coverage {
        writeln!(
            text,
            "coverage {name} hits={} required={}",
            bin.hits, bin.min_hits
        )
        .unwrap();
    }
    for (alias, sample) in &outcome.observations {
        writeln!(
            text,
            "observe @{alias} {}={} width={} tick={} cycle={} phase={}",
            sample.path, sample.value, sample.width, sample.tick, sample.cycle, sample.phase
        )
        .unwrap();
    }
    if let Some(replay) = &report.replay {
        writeln!(
            text,
            "replay {} steps={} original={} attempts={}",
            replay.kind, replay.steps, replay.original_steps, replay.attempts
        )
        .unwrap();
        if let Some(cycle) = replay.cycle {
            writeln!(text, "Replay fails at cycle {cycle}.").unwrap();
        }
        if replay.kind == "plan_only" {
            writeln!(
                text,
                "Replay contains stimulus only. Rerun --plan with --seed {} for this verdict.",
                report.seed
            )
            .unwrap();
        }
        if replay.budget_exhausted {
            writeln!(text, "Replay reduction budget reached.").unwrap();
        }
    }
    text
}

// Keep the full bundle in memory for shared destination preflight, but never
// allocate unbounded waveform data from a long or wide failing test.
#[derive(Default)]
pub(crate) struct WaveBuffer(pub Vec<u8>);

impl Write for WaveBuffer {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.0.len().saturating_add(bytes.len()) > 64 * 1024 * 1024 {
            return Err(io::Error::other("failure VCD exceeds 64 MiB budget"));
        }
        self.0.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
