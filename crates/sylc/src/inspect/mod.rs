//! Read-only hardware inspection over the same analysis used by check and emit.
mod human;
mod locations;

use crate::{cli_error, output::write_stdout, project::Analysis};
use syl_session::{
    CancellationToken,
    hardware::{HardwareError, HardwareIndex, InspectOptions},
};
use syl_span::Diagnostic;

#[derive(clap::Args, Debug, PartialEq, Eq)]
pub(crate) struct Options {
    /// Root module name or dotted canonical path. Inferred for one root.
    #[arg(long, value_name = "NAME", conflicts_with = "instance")]
    top: Option<String>,
    /// Override a natural number or boolean parameter. Repeat for more bindings.
    #[arg(long = "param", value_name = "K=V", conflicts_with = "instance")]
    params: Vec<String>,
    /// Trace one signal by full or top-relative source path. Omit to list all.
    #[arg(long, value_name = "ID")]
    signal: Option<String>,
    /// Maximum edges in a combinational path (1..=256).
    #[arg(long, default_value_t = InspectOptions::default().max_depth)]
    max_depth: usize,
    /// Maximum paths across both directions (1..=1024).
    #[arg(long, default_value_t = InspectOptions::default().max_paths)]
    max_paths: usize,
    /// Write versioned JSON to stdout. See api/inspect-v1.schema.json.
    #[arg(long)]
    json: bool,
}

pub(crate) fn run(args: &Options, analysis: &Analysis) -> Result<(), Box<Diagnostic>> {
    let target = crate::instance::Concrete::select(analysis, args.top.as_deref(), &args.params)
        .map_err(|err| cli_error("E_INSPECT_PARAM", err.message))?;
    let token = CancellationToken::new();
    let index = HardwareIndex::with_parameters(
        &analysis.snapshot,
        None,
        target.top,
        &target.parameters,
        &token,
    )
    .map_err(diagnostic)?;
    let request = InspectOptions {
        signal: args.signal.clone(),
        max_depth: args.max_depth,
        max_paths: args.max_paths,
    };
    let mut report = index.inspect(&request, &token).map_err(diagnostic)?;
    locations::stabilize(&mut report, analysis.snapshot.source_map());
    let text = if args.json {
        let mut json = serde_json::to_string(&report).map_err(|err| {
            cli_error(
                "E_INSPECT",
                format!("failed to encode inspection JSON: {err}"),
            )
        })?;
        json.push('\n');
        json
    } else {
        human::render(&report)
            .map_err(|err| cli_error("E_INSPECT", format!("failed to render inspection: {err}")))?
    };
    write_stdout(&text)
}

fn diagnostic(error: HardwareError) -> Box<Diagnostic> {
    let (code, hint) = match &error {
        HardwareError::UnknownTop { .. } => ("E_INSPECT_TOP", ". Omit --top to discover roots."),
        HardwareError::AmbiguousTop { .. } => ("E_INSPECT_TOP", " with --top."),
        HardwareError::UnknownSignal { .. } => {
            ("E_INSPECT_SIGNAL", ". Omit --signal to list available IDs.")
        }
        HardwareError::InvalidLimit { .. } | HardwareError::LimitExceeded(_) => {
            ("E_INSPECT_LIMIT", "")
        }
        _ => ("E_INSPECT", ""),
    };
    cli_error(code, format!("{error}{hint}"))
}
