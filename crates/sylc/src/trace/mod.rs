//! Inspect four-state VCD data without loading the whole waveform into memory.
mod budget;
mod compare;
mod evidence;
mod input;
mod links;
mod provenance;
mod report;
mod rtl;

pub(crate) use provenance::{source_digest, with_provenance};

use crate::{cli::CommonArgs, cli_error};
use budget::Budget;
use clap::{Args, ValueEnum};
use input::Input;
use links::Links;
use report::{Change, Report, Signal};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
};
use syl_sim::vcd::compare::DEFAULT_VALUE_BYTES;
use syl_span::Diagnostic;

type Result<T> = std::result::Result<T, Box<Diagnostic>>;

fn error(message: impl Into<String>) -> Box<Diagnostic> {
    cli_error("E_TRACE", message)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, ValueEnum)]
enum Edge {
    #[default]
    Rising,
    Falling,
}

#[derive(Clone, Debug, PartialEq, Eq, Args)]
#[command(group(clap::ArgGroup::new("selected").args(["top", "instance", "case"]).multiple(true)))]
#[command(group(clap::ArgGroup::new("binding").args(["top", "case"]).multiple(true)))]
pub(crate) struct TraceArgs {
    /// Four-state VCD from sylc sim or an external simulator.
    #[arg(long, value_name = "PATH")]
    vcd: PathBuf,
    /// Link signals to Syl. Start paths with this exact top name or the
    /// canonical top recorded by --instance.
    #[arg(long, value_name = "CELL", conflicts_with = "instance")]
    top: Option<String>,
    /// Specialize the selected Syl cell, as for sim. Repeat for more parameters.
    #[arg(
        long = "param",
        value_name = "K=V",
        requires = "binding",
        conflicts_with = "instance"
    )]
    params: Vec<String>,
    /// Check an emit --source-map file against RTL regenerated in memory.
    /// The CLI never opens files named inside the map. Verify the reported
    /// SHA-256 digests before navigating to the generated ranges.
    #[arg(long, value_name = "PATH", requires = "selected")]
    source_map: Option<PathBuf>,
    /// Strip this enclosing VCD scope before selecting paths (for example TOP).
    #[arg(long, value_name = "PREFIX")]
    scope: Option<String>,
    /// Exact path after scope removal and optional --top linking. Repeat for
    /// more signals. In raw paths prefix literal dots and backslashes with a backslash.
    #[arg(long = "signal", value_name = "PATH")]
    signals: Vec<String>,
    /// Sample at this VCD tick after settling (default last recorded tick).
    #[arg(long, value_name = "TICK")]
    at: Option<u64>,
    /// Include each --signal change through the selected tick.
    #[arg(long, requires = "signals")]
    changes: bool,
    /// Compare the selected paths and exit 1 on the first difference. By default
    /// compare the union of settled timestamps over identical recording intervals.
    /// An unequal duration or edge count fails, preserving any earlier mismatch.
    #[arg(long, value_name = "VCD", conflicts_with_all = ["at", "changes"])]
    compare: Option<PathBuf>,
    /// Strip an enclosing scope from the second recording.
    #[arg(long, value_name = "PREFIX", requires = "compare")]
    compare_scope: Option<String>,
    /// Compare raw tick numbers even when the timescales differ.
    #[arg(long, requires = "compare", conflicts_with = "clock")]
    by_tick: bool,
    /// Compare after each known edge of this clock, paired by ordinal.
    #[arg(long, value_name = "PATH", requires = "compare")]
    clock: Option<String>,
    /// Verify the exact native replay VCD against a counterexample.json.
    /// Requires --top or --instance. For --compare, use rising --clock to
    /// check every input and the selected signals (default top outputs).
    #[arg(long, value_name = "PATH", conflicts_with_all = ["scope", "context", "by_tick"])]
    witness: Option<PathBuf>,
    /// Verify a recorded assertion or output expectation from test --case-out.
    /// Use the native replay scope in --signal and --clock. Any explicit
    /// --top or --param must agree with the recorded instance.
    /// As with --witness, --compare requires rising --clock.
    #[arg(long, value_name = "PATH",
        conflicts_with_all = ["instance", "witness", "scope", "context", "by_tick"])]
    case: Option<PathBuf>,
    /// Edge for --clock (default rising).
    #[arg(long, value_enum, requires = "clock")]
    edge: Option<Edge>,
    /// Samples before and after the first mismatch (default 2).
    #[arg(long, value_name = "N", requires = "compare", value_parser = clap::value_parser!(u16).range(0..=64))]
    context: Option<u16>,
    /// Byte budget for binary values, change rows and packed comparison history
    /// (default 64 MiB). Long recordings can be streamed with narrow selections.
    #[arg(long, value_name = "N", default_value_t = DEFAULT_VALUE_BYTES, value_parser = clap::value_parser!(u64).range(1..))]
    max_value_bytes: u64,
    /// Write a versioned JSON report with decimal string timestamps.
    #[arg(long)]
    json: bool,
}

impl TraceArgs {
    pub(crate) fn requires_analysis(&self, common: &CommonArgs) -> bool {
        self.top.is_some() || self.case.is_some() || common.instance.is_some()
    }
}

pub(crate) fn raw(options: &TraceArgs, common: &CommonArgs) -> Result<()> {
    if options.witness.is_some() {
        return Err(cli_error(
            "E_CLI",
            "trace --witness requires --top or --instance and Syl sources",
        ));
    }
    if common.manifest.is_some()
        || !common.std_roots.is_empty()
        || !common.package_roots.is_empty()
        || common.no_std
    {
        return Err(cli_error(
            "E_CLI",
            "raw VCD queries do not load a Syl project",
        ));
    }
    run(options, None)
}

pub(crate) fn linked(options: &TraceArgs, analysis: &crate::project::Analysis) -> Result<()> {
    if options.compare.is_some()
        && options.clock.is_none()
        && (options.case.is_some() || options.witness.is_some())
    {
        return Err(cli_error(
            "E_CLI",
            "trace evidence comparison requires --clock",
        ));
    }
    if let Some(path) = &options.case {
        return evidence::case(options, analysis, path);
    }
    let target =
        crate::instance::Concrete::select(analysis, options.top.as_deref(), &options.params)?;
    let (links, design) = Links::new(analysis, options, target)?;
    if let Some(path) = &options.witness {
        return evidence::witness(options, &analysis.snapshot, &links, &design, path);
    }
    drop(design);
    run(options, Some(&links))
}

fn run(options: &TraceArgs, links: Option<&Links<'_>>) -> Result<()> {
    let input = Input::open(&options.vcd, options.scope.as_deref(), options, links)?;
    let mut report = if let Some(path) = &options.compare {
        let other = Input::open(path, options.compare_scope.as_deref(), options, links)?;
        compare::run(input, other, options)?
    } else {
        query(input, options)?
    };
    if let Some(links) = links {
        links.annotate(&mut report);
    }
    crate::output::write_stdout(&report.render(options.json))?;
    if let Some(diff) = &report.mismatch {
        let mut message = diff.description();
        if let Some(warning) = report
            .comparison
            .as_ref()
            .and_then(|c| c.coverage.warning.as_ref())
        {
            message.push_str(&format!(" (incomplete coverage, {warning})"));
        }
        let mut diagnostic = cli_error("E_TRACE_MISMATCH", message);
        if let Some(links) = links {
            diagnostic.span = links.span(&diff.path);
        }
        return Err(diagnostic);
    }
    Ok(())
}

#[derive(Default)]
struct History {
    aliases: u64,
    changes: Vec<Change>,
}

fn query(input: Input<impl std::io::Read>, options: &TraceArgs) -> Result<Report> {
    let mut budget = Budget::new(options.max_value_bytes);
    let mut ids = BTreeSet::new();
    for binding in input.bindings.values() {
        budget.signal(binding.signal.width)?;
        ids.insert(binding.signal.id);
    }
    let mut stream = input.reader.select(|_, signal| ids.contains(&signal.id));
    let mut range = None;
    let mut values = BTreeMap::new();
    let mut histories = BTreeMap::new();
    if options.changes {
        for binding in input.bindings.values() {
            histories
                .entry(binding.signal.id)
                .or_insert_with(History::default)
                .aliases += 1;
        }
    }
    while let Some(tick) = stream.next_tick().map_err(|err| input.source.error(err))? {
        range.get_or_insert((tick.time, tick.time)).1 = tick.time;
        if options.at.is_some_and(|at| tick.time > at) {
            // Keep validating the rest of the dump, even for an early query.
            continue;
        }
        for (id, value) in tick.updates {
            if values.get(&id) == Some(&value) {
                continue;
            }
            if let Some(history) = histories.get_mut(&id) {
                budget.change(value.width(), tick.time, history.aliases)?;
                history.changes.push(Change {
                    time: tick.time.to_string(),
                    value: value.to_binary(),
                });
            }
            values.insert(id, value);
        }
    }
    let (start, end) = range.ok_or_else(|| input.source.error("no VCD timestamps or values"))?;
    let at = options.at.unwrap_or(end);
    if !(start..=end).contains(&at) {
        return Err(error(format!(
            "tick {at} is outside the recorded interval {start}..={end}"
        )));
    }
    let signals = input
        .bindings
        .iter()
        .map(|(path, binding)| {
            let id = binding.signal.id;
            let mut signal = Signal::new(path, binding, values.get(&id));
            if let Some(history) = histories.get_mut(&id) {
                history.aliases -= 1;
                signal.changes = Some(if history.aliases == 0 {
                    std::mem::take(&mut history.changes)
                } else {
                    history.changes.clone()
                });
            }
            signal
        })
        .collect();
    Ok(Report::new(
        input.source.recording((start, end)),
        at,
        signals,
    ))
}
