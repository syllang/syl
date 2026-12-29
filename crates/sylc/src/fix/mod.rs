//! A candidate is a description of a change. Only a fresh compiler analysis
//! can construct the overlay. No user-provided range or path is applied.
mod compare;
mod protect;
mod verify;

use crate::{Report, cli_error, diagnostics::project_error, output, project::ResolvedProject};
use serde_json::{Value, json};
use std::{
    fs::File,
    io::{self, Read},
    path::{Path, PathBuf},
};
use syl_session::{AnalysisSnapshot, CancellationToken, DiagnosticEdit};
use syl_span::Diagnostic;

type Result<T> = std::result::Result<T, Box<Diagnostic>>;
pub(crate) const MAX_CANDIDATE_BYTES: usize = 128 * 1024;

#[derive(Debug, PartialEq, Eq, clap::Args)]
pub(crate) struct Options {
    /// Write a versioned candidate or verification report on stdout.
    #[arg(long)]
    json: bool,
    /// Verify the entire earlier fix --json report against the current project. Use - for stdin.
    #[arg(long, value_name = "CANDIDATE")]
    verify: Option<PathBuf>,
    /// With --verify, run a native test plan whose top and output match the edit.
    #[arg(long, value_name = "FILE")]
    plan: Option<PathBuf>,
}

pub(crate) fn run(
    resolve: impl Fn() -> Result<ResolvedProject>,
    options: &Options,
    report: &mut Report,
) -> Result<()> {
    let verify = match (&options.verify, &options.plan) {
        (Some(input), Some(plan)) => {
            let bytes = if input == Path::new("-") {
                read(io::stdin().lock(), input, MAX_CANDIDATE_BYTES)?
            } else {
                read_file(input, MAX_CANDIDATE_BYTES)?
            };
            Some((bytes, plan))
        }
        (None, None) => None,
        _ => {
            return Err(cli_error(
                "E_CLI",
                "fix requires --verify and --plan together",
            ));
        }
    };
    let project = resolve()?;
    let inputs = project.require_inputs()?;
    let mut host = project.analysis_host()?;
    let original = host.load(inputs).map_err(project_error)?;
    let token = CancellationToken::new();
    let Some(edit) = original.diagnostic_edit(&token).map_err(project_error)? else {
        preserve(report, &original);
        return Err(if verify.is_some() {
            stale()
        } else {
            cli_error(
                "E_FIX_UNAVAILABLE",
                "no single redundant output drive can be removed unambiguously",
            )
        });
    };
    protect::target(&project, &original, &edit)?;
    let mut result = json!({
        "schema_version": 1, "status": "candidate",
        "candidate": edit, "verification": null,
    });
    // Leave room for the newline. A report printed here must be usable as
    // verification input, even for an exceptionally long module name.
    if result.to_string().len() >= MAX_CANDIDATE_BYTES {
        return Err(cli_error(
            "E_FIX_UNAVAILABLE",
            "the candidate exceeds the verification input limit",
        ));
    }
    if let Some((bytes, plan)) = verify {
        if !compare::matches(&result, &bytes) {
            return Err(stale());
        }
        let verdict = verify::staged(&mut host, &original, &edit, plan)?;
        // Re-discover the manifest and imports after simulation. A cached
        // snapshot from the overlay host cannot detect every external change.
        let project = resolve()?;
        let current = project
            .analysis_host()?
            .load(project.require_inputs()?)
            .map_err(project_error)?;
        if original.content_digest(&token).map_err(project_error)?
            != current.content_digest(&token).map_err(project_error)?
        {
            return Err(stale());
        }
        protect::target(&project, &current, &edit)?;
        result["status"] = json!("verified");
        result["verification"] = verdict;
    }
    render(&edit, &result, options.json)
}

fn preserve(report: &mut Report, snapshot: &AnalysisSnapshot) {
    report.source_map = snapshot.source_map().clone();
    report.diagnostics.extend_from_slice(snapshot.diagnostics());
    if !report.has_errors() {
        report.diagnostics.extend(snapshot.semantic_diagnostics());
    }
}

fn stale() -> Box<Diagnostic> {
    cli_error(
        "E_FIX_STALE",
        "the candidate does not match the current project. Run fix --json again",
    )
}

fn read_file(path: &Path, limit: usize) -> Result<Vec<u8>> {
    if !std::fs::metadata(path).is_ok_and(|m| m.is_file()) {
        return Err(cli_error(
            "E_IO",
            format!("{} must be a regular file", path.display()),
        ));
    }
    let file =
        File::open(path).map_err(|e| cli_error("E_IO", format!("{}: {e}", path.display())))?;
    read(file, path, limit)
}

fn read(reader: impl Read, path: &Path, limit: usize) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    reader
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| cli_error("E_IO", format!("{}: {e}", path.display())))?;
    if bytes.len() > limit {
        return Err(cli_error(
            "E_IO",
            format!("{} exceeds {limit} bytes", path.display()),
        ));
    }
    Ok(bytes)
}

fn render(edit: &DiagnosticEdit, result: &Value, json: bool) -> Result<()> {
    if json {
        return output::write_stdout_line(result);
    }
    let (module, port) = edit.target();
    let position = edit.diagnostic_range().start;
    let summary = if result["status"] == "verified" {
        "Verification passed. No files were changed."
    } else {
        "Preview only. Use fix --json and verify the report with --verify and --plan."
    };
    output::write_stdout_line(format!(
        "Remove the duplicate drive of {}.{port} at {}:{}:{}\n{summary}",
        module.join("."),
        edit.uri(),
        position.line + 1,
        position.character + 1
    ))
}
