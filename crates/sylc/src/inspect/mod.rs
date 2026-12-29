//! Read-only hardware inspection over the same analysis used by check and emit.
mod human;
mod locations;

use crate::{cli_error, output::write_stdout, project::Analysis};
use syl_session::{
    CancellationToken,
    hardware::{HardwareError, HardwareIndex, InspectOptions, PageRequest},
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
    /// Show the selected signal, its ancestors and incident crossings. JSON uses inspect-v2.
    #[arg(long, requires = "signal")]
    focus: bool,
    /// Page direct dependencies with --focus, drivers first, then consumers (1..=256).
    #[arg(long, requires = "focus", value_name = "N")]
    page_size: Option<usize>,
    /// Resume the same query with its previous next cursor and page size.
    #[arg(long, requires = "page_size", value_name = "TOKEN")]
    cursor: Option<String>,
    /// Maximum edges in a combinational path (1..=256).
    #[arg(long, default_value_t = InspectOptions::default().max_depth)]
    max_depth: usize,
    /// Maximum paths across both directions (1..=1024).
    #[arg(long, default_value_t = InspectOptions::default().max_paths)]
    max_paths: usize,
    /// Write versioned JSON to stdout. See api/inspect-v1.schema.json or inspect-v2 with --focus.
    #[arg(long)]
    json: bool,
}

pub(crate) fn run(args: &Options, analysis: &Analysis) -> Result<(), Box<Diagnostic>> {
    let target =
        crate::instance::Concrete::for_inspection(analysis, args.top.as_deref(), &args.params)?;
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
    let sources = analysis.snapshot.source_map();
    if args.focus {
        let mut report = match args.page_size {
            Some(size) => index.inspect_focused_page(
                &request,
                PageRequest {
                    size,
                    cursor: args.cursor.as_deref(),
                },
                &token,
            ),
            None => index.inspect_focused(&request, &token),
        }
        .map_err(focus_diagnostic)?;
        locations::stabilize(
            sources,
            &mut report.hierarchy,
            &mut report.signals,
            &mut report.cdc_edges,
            &mut report.paths,
        );
        output(args.json, &report, human::render_focus)
    } else {
        let mut report = index.inspect(&request, &token).map_err(diagnostic)?;
        locations::stabilize(
            sources,
            &mut report.hierarchy,
            &mut report.signals,
            &mut report.cdc_edges,
            &mut report.paths,
        );
        output(args.json, &report, human::render)
    }
}

fn output<T: serde::Serialize>(
    json: bool,
    report: &T,
    render: fn(&T) -> Result<String, std::fmt::Error>,
) -> Result<(), Box<Diagnostic>> {
    let text = if json {
        let mut json = serde_json::to_string(report).map_err(|err| {
            cli_error(
                "E_INSPECT",
                format!("failed to encode inspection JSON: {err}"),
            )
        })?;
        json.push('\n');
        json
    } else {
        render(report)
            .map_err(|err| cli_error("E_INSPECT", format!("failed to render inspection: {err}")))?
    };
    write_stdout(&text)
}

fn focus_diagnostic(error: HardwareError) -> Box<Diagnostic> {
    if matches!(error, HardwareError::UnknownSignal { .. }) {
        return cli_error(
            "E_INSPECT_SIGNAL",
            format!(
                "{error}. Omit --focus and --signal together with any paging options to list available IDs."
            ),
        );
    }
    diagnostic(error)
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
