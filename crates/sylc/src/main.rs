mod build;
mod capabilities;
mod case;
mod cli;
mod csr;
mod deps;
mod diagnostics;
mod dispatch;
mod emit;
mod explain;
mod file_identity;
mod formal;
mod import_sv;
mod inspect;
mod instance;
mod invocation;
mod output;
mod plan;
mod project;
mod rtl;
mod runner;
mod sim;
pub mod source_map;
mod strict_json;
mod tool_workspace;
mod trace;
mod workflow;

use cli::SylcApp;
use diagnostics::{DiagnosticRenderer, Report, cli_error, project_error_io};
use std::{
    env,
    io::{self, Write},
    path::Path,
    process::ExitCode,
};

fn main() -> ExitCode {
    let app = SylcApp::parse();
    let format = app.common.diagnostics_format;
    let cwd = env::current_dir();
    let display_base = cwd.as_deref().unwrap_or(Path::new("."));
    let mut report = Report::default();
    let result = app
        .into_invocation()
        .map_err(|err| cli_error("E_CLI", err))
        .and_then(|invocation| {
            let cwd = cwd.as_ref().map_err(|err| {
                cli_error("E_IO", format!("failed to read current directory: {err}"))
            })?;
            dispatch::run(invocation, cwd, &mut report)
        });
    if let Err(diagnostic) = result {
        report.diagnostics.push(*diagnostic);
    }
    let renderer = DiagnosticRenderer::new(&report.source_map, display_base);
    let output = renderer.render(format, &report.diagnostics);
    let write_failed = io::stderr().lock().write_all(output.as_bytes()).is_err();
    if report.has_errors() || write_failed {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}
