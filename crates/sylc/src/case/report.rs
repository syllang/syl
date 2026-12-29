//! Only a verified first failure authorizes publishing replay artifacts.
use super::{Options, Rejection, Result, TestCase, read::invalid, verify::Status};
use crate::{diagnostics::source_position, output, plan::WaveBuffer, project::Analysis};
use serde_json::{Value, json};
use std::{io::Write, path::Path};
use syl_sim::bench::ReplayFailure;
use syl_span::Span;

pub(crate) fn run(analysis: &Analysis, path: &Path, options: &Options) -> Result<()> {
    let case = match TestCase::read(path) {
        Ok(case) => case,
        Err(e) => return finish(analysis, options, None, Err(e.into())),
    };
    let verdict = execute(analysis, path, options, &case);
    finish(analysis, options, Some(&case), verdict)
}

fn execute(
    analysis: &Analysis,
    path: &Path,
    options: &Options,
    case: &TestCase,
) -> std::result::Result<ReplayFailure, Rejection> {
    case.validate_target(options.top.as_deref(), &options.params)?;
    let mut wave = WaveBuffer::default();
    let writer = options.vcd.as_ref().map(|_| &mut wave as &mut dyn Write);
    let (observed, _) = if options.compare_source {
        case.check(analysis, true, writer)
    } else {
        case.verified_replay(analysis, writer)
    }?;
    let mut outputs = Vec::new();
    let stimulus;
    if let Some(out) = &options.stimulus_out {
        stimulus = format!(
            "{}\n",
            serde_json::to_string(&case.stimulus).map_err(invalid)?
        );
        outputs.push((out.clone(), Some(stimulus.as_str())));
    }
    if let Some(out) = &options.vcd {
        let text = std::str::from_utf8(&wave.0).map_err(invalid)?;
        outputs.push((out.clone(), Some(text)));
    }
    if !outputs.is_empty() {
        output::write_conditional_outputs(
            outputs,
            analysis.protected().chain([path]),
            "--stimulus-out and --vcd require different destinations",
        )?;
    }
    Ok(observed)
}

fn sample(analysis: &Analysis, event: &ReplayFailure, matched_phase: Option<&str>) -> Value {
    let location = |span: Span| {
        let file = analysis.snapshot.source_map().file(span.source)?;
        let (line, column) = source_position(file, span);
        Some(json!({"line":line, "column":column, "byte_start":span.start, "byte_end":span.end}))
    };
    match event {
        ReplayFailure::Assertion {
            step,
            phase,
            failure,
        } => json!({
            "kind":"assertion", "step":step, "phase":phase, "cycle":failure.cycle,
            "path":failure.path, "message":failure.message, "assertion_id":failure.assert_id.0,
            "location":location(failure.span),
        }),
        ReplayFailure::Mismatch {
            step,
            cycle,
            path,
            expected,
            observed,
            span,
        } => json!({
            "kind":"mismatch", "step":step, "phase":matched_phase.unwrap_or("expect"),
            "cycle":cycle, "path":path, "expected":expected, "observed":observed,
            "location":location(*span),
        }),
        ReplayFailure::Runtime {
            step,
            phase,
            cycle,
            message,
        } => json!({
            "kind":"runtime", "step":step, "phase":phase, "cycle":cycle, "message":message,
        }),
    }
}

fn finish(
    analysis: &Analysis,
    options: &Options,
    case: Option<&TestCase>,
    verdict: std::result::Result<ReplayFailure, Rejection>,
) -> Result<()> {
    let expected = case.and_then(|c| c.expected.as_ref());
    let (status, message, event) = match &verdict {
        Ok(failure) => {
            let original = expected.ok_or_else(|| invalid("missing expected failure"))?;
            let actual = match failure {
                ReplayFailure::Assertion { failure, .. } => failure.to_string(),
                ReplayFailure::Mismatch {
                    cycle,
                    path,
                    expected,
                    observed,
                    ..
                } => format!("cycle {cycle}, {path}: expected {expected}, observed {observed}"),
                ReplayFailure::Runtime { message, .. } => message.clone(),
            };
            let mut message = format!(
                "reproduced {actual} (original cycle {}, {})",
                original.cycle, original.phase
            );
            if let Some(loc) = &original.location {
                message.push_str(&format!(" at {}:{}:{}", loc.module, loc.line, loc.column));
            }
            (Status::Reproduced, message, Some(failure))
        }
        Err(rejection) => (
            rejection.status,
            rejection.diagnostic.message.clone(),
            rejection.observed.as_deref(),
        ),
    };
    if options.json {
        let phase = expected
            .filter(|_| verdict.is_ok())
            .map(|f| f.phase.as_str());
        let document = json!({
            "schema_version":1,"mode":"case","status":status,"message":message,
            "top":case.map(|c|c.top.as_str()),"seed":case.map(|c|c.seed),
            "kind":case.map(|c|c.kind.as_str()),"instance_sha256":case.map(|c|&c.instance_sha256),
            "original_cycle":expected.map(|f|f.cycle),"replay_cycle":case.and_then(|c|c.replay_cycle),
            "expected":expected,"observed":event.map(|e|sample(analysis,e,phase)),
        });
        output::write_stdout(&format!("{document}\n"))?;
    } else if verdict.is_ok() {
        output::write_stdout(&format!("{message}\n"))?;
    }
    verdict.map(|_| ()).map_err(Into::into)
}
