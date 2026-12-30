//! Clap declarations and the normalized commands accepted by the driver.
use crate::build::{BuildOptions, ReportOptions, SynthOptions};
use crate::formal::args as formal;
use clap::builder::{PossibleValuesParser, TypedValueParser};
use clap::{Args, Parser, Subcommand, ValueEnum};
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, ValueEnum)]
pub(crate) enum DiagnosticsFormat {
    #[default]
    Human,
    Json,
}

#[derive(Debug, Args)]
pub(crate) struct CommonArgs {
    /// Use this project manifest instead of searching for syl.toml.
    #[arg(long = "manifest", value_name = "PATH", global = true)]
    pub manifest: Option<PathBuf>,
    /// Verify a saved instance against the selected project before checking it.
    #[arg(long, value_name = "JSON", global = true)]
    pub instance: Option<PathBuf>,
    /// Select a memory image relative to the working directory. Repeat per declared file. Project SHA-256 pins still apply.
    #[arg(long = "resource", value_name = "DECLARED=PATH", global = true)]
    pub resources: Vec<String>,
    /// Search this standard library root before manifest roots.
    #[arg(long = "std-root", value_name = "PATH", global = true)]
    pub std_roots: Vec<PathBuf>,
    /// Disable implicit standard library discovery (explicit roots still work).
    #[arg(long, global = true)]
    pub no_std: bool,
    /// Search this package root before manifest roots.
    #[arg(long = "package-root", value_name = "PATH", global = true)]
    pub package_roots: Vec<PathBuf>,
    /// Format compiler diagnostics on stderr.
    #[arg(long = "diagnostics-format", value_enum, default_value_t = DiagnosticsFormat::Human, global = true)]
    pub diagnostics_format: DiagnosticsFormat,
    /// Write one JSON result to stderr, including usage errors. Overrides --diagnostics-format.
    #[arg(long, global = true)]
    pub machine: bool,
}

#[derive(Debug, Parser)]
#[command(
    name = "sylc",
    version,
    about = "Command-line compiler for Syl.",
    subcommand_precedence_over_arg = true
)]
pub(crate) struct SylcApp {
    #[command(subcommand)]
    pub command: Option<SylcCommand>,
    #[command(flatten)]
    pub common: CommonArgs,
    #[command(flatten)]
    pub legacy: EmitArgs,
}

// Build arguments only for the requested command. The capabilities inventory
// explicitly builds the complete tree before inspecting its arguments.
#[derive(Debug, Subcommand)]
#[command(defer = true)]
pub(crate) enum SylcCommand {
    /// Validate a TOML register map or generate a SimpleBus cell, C, Rust and Markdown.
    Csr(crate::csr::CsrArgs),
    /// Verify dependencies offline or explicitly refresh syl.lock.
    Deps(crate::deps::Options),
    /// List commands, flags and machine-readable outputs without loading a project.
    Capabilities(crate::capabilities::Options),
    /// Explain a diagnostic code and show a checked example correction.
    Explain(crate::explain::Options),
    /// Type-check and run elaboration DRC, optionally for a concrete top.
    Check {
        #[command(flatten)]
        options: crate::instance::CheckOptions,
        #[command(flatten)]
        files: CheckArgs,
    },
    /// Export a selected top, effective parameters and input digests as JSON.
    Instance {
        #[command(flatten)]
        options: crate::instance::Export,
        #[command(flatten)]
        files: CheckArgs,
    },
    /// Preview a redundant output drive removal, or verify it without writing source files.
    Fix {
        #[command(flatten)]
        options: crate::fix::Options,
        #[command(flatten)]
        files: CheckArgs,
    },
    /// Bind a SystemVerilog module to an extern cell using Verilator.
    ImportSv {
        #[command(flatten)]
        options: crate::import_sv::Options,
        /// Standalone .v or .sv files in compilation order.
        #[arg(required = true, value_name = "SOURCE")]
        inputs: Vec<PathBuf>,
    },
    /// Inspect hierarchy, drivers, consumers, structural latency and clock crossings.
    Inspect {
        #[command(flatten)]
        options: crate::inspect::Options,
        #[command(flatten)]
        files: CheckArgs,
    },
    /// Create a project in the current directory or at PATH.
    Init {
        #[arg(default_value = ".")]
        path: PathBuf,
    },
    /// Create a project at PATH.
    New { path: PathBuf },
    /// Format Syl sources recursively.
    Fmt {
        /// Report files that need formatting without rewriting them.
        #[arg(long)]
        check: bool,
        #[command(flatten)]
        files: CheckArgs,
    },
    /// Run native Test* and test_* cells or a declarative test plan.
    Test {
        #[command(flatten)]
        options: TestOptions,
        #[command(flatten)]
        files: CheckArgs,
    },
    /// Prove the selected top's Syl assertions by k-induction, or run bounded checks.
    Prove {
        #[command(flatten)]
        options: formal::ProveOptions,
        #[command(flatten)]
        files: CheckArgs,
    },
    /// Find a bounded witness for an explicit post-reset output or Stream goal.
    Cover {
        #[command(flatten)]
        options: formal::CoverOptions,
        #[command(flatten)]
        files: CheckArgs,
    },
    /// Verify the first failure in a native test case or formal witness.
    Replay {
        #[command(flatten)]
        options: crate::case::ReplayArgs,
        #[command(flatten)]
        files: CheckArgs,
    },
    /// Simulate a single trace or a deterministic batch.
    Sim(Box<SimArgs>),
    /// Build a dependency-ordered RTL bundle and document its top-level interface.
    Build {
        #[command(flatten)]
        options: BuildOptions,
        #[command(flatten)]
        files: CheckArgs,
    },
    /// Synthesize one reachable top with Yosys and report mapped primitives.
    Synth {
        #[command(flatten)]
        options: SynthOptions,
        #[command(flatten)]
        files: CheckArgs,
    },
    /// Read a saved hardware report without loading a project.
    Report(ReportOptions),
    /// Inspect four-state VCD signals or compare recordings with optional source links.
    Trace {
        #[command(flatten)]
        options: crate::trace::TraceArgs,
        #[command(flatten)]
        files: CheckArgs,
    },
    /// Check and emit SystemVerilog to stdout or --out.
    Emit(EmitArgs),
}
#[derive(Debug, PartialEq, Eq, Args)]
pub(crate) struct TestOptions {
    /// Clock cycles after reset (at least one).
    #[arg(long, default_value_t = 16, value_parser=clap::value_parser!(u64).range(1..))]
    pub cycles: u64,
    /// Initial clock cycles with reset asserted.
    #[arg(long, default_value_t = 1)]
    pub reset_cycles: u64,
    /// Only run cells whose names contain this substring.
    #[arg(long)]
    pub filter: Option<String>,
    /// Write one machine-readable test report to stdout.
    #[arg(long)]
    pub json: bool,
    #[command(flatten)]
    pub bench: crate::plan::PlanArgs,
}

fn cpu_mode_parser() -> impl TypedValueParser<Value = syl_sim::CpuSimdMode> {
    PossibleValuesParser::new(["auto", "batch", "family"]).map(|name| match name.as_str() {
        "batch" => syl_sim::CpuSimdMode::Batch,
        "family" => syl_sim::CpuSimdMode::Family,
        _ => syl_sim::CpuSimdMode::Auto,
    })
}

#[derive(Debug, PartialEq, Eq, Args)]
#[command(group(clap::ArgGroup::new("selected").args(["top", "instance"]).required(true)))]
pub(crate) struct SimArgs {
    /// Syl source file or directory.
    #[arg(required_unless_present_any = ["manifest", "instance"])]
    pub input: Option<PathBuf>,
    /// Name of the top cell to simulate.
    #[arg(long)]
    pub top: Option<String>,
    /// Run a persistent four-state reference simulation over JSON Lines on stdin/stdout.
    #[arg(long, conflicts_with_all = [
        "cycles", "stimulus", "vcd", "backend", "batch", "seed", "threads",
        "cpu_mode", "gpu_mode", "replay_vcd", "gpu_cache_dir", "no_gpu_cache",
        "externs", "reference_model", "model_timeout_ms",
    ])]
    pub interactive: bool,
    /// Number of automatic clock cycles, including the reset cycle.
    #[arg(long, conflicts_with = "stimulus", default_value_t = 1)]
    pub cycles: u64,
    /// Set a natural number or boolean parameter on the top cell.
    #[arg(long = "param", value_name = "K=V", conflicts_with = "instance")]
    pub params: Vec<String>,
    /// Overlay readmemh data before simulation (repeatable).
    #[arg(long = "mem-init", value_name = "MEMORY=FILE")]
    pub mem_init: Vec<String>,
    /// JSON array of steps with drive, clocks and expect fields. Excludes batch options.
    /// Use each port once per map. Unsigned values must fit the port.
    #[arg(long)]
    pub stimulus: Option<PathBuf>,
    /// Write the reference trace waveform. Excludes batch options.
    #[arg(long)]
    pub vcd: Option<PathBuf>,
    /// Fail on overlapping true guards in a unique selection.
    #[arg(long)]
    pub strict_unique: bool,
    /// Reject X or Z on top outputs after a step and on assertion conditions or resets at sampling edges.
    #[arg(long)]
    pub fail_on_x: bool,
    #[command(flatten)]
    pub models: crate::sim::ModelOptions,
    /// Simulation backend (default auto).
    #[arg(long,value_parser=["auto","cpu-ref","cpu-simd","cpu-jit","gpu-cuda"])]
    pub backend: Option<String>,
    /// Number of independent deterministic trajectories (at least 1, default 1).
    #[arg(long)]
    pub batch: Option<usize>,
    /// Base seed for deterministic stimuli (default 0).
    #[arg(long)]
    pub seed: Option<u64>,
    /// Number of CPU SIMD host workers (at least 1).
    #[arg(long)]
    pub threads: Option<usize>,
    /// CPU SIMD mapping for deterministic stimuli.
    #[arg(long, value_parser = cpu_mode_parser())]
    pub cpu_mode: Option<syl_sim::CpuSimdMode>,
    /// CUDA parallel mapping (default auto).
    #[arg(long,value_parser=["auto","batch","family"])]
    pub gpu_mode: Option<String>,
    /// Write a reference waveform for the first batch assertion failure.
    #[arg(long)]
    pub replay_vcd: Option<PathBuf>,
    /// Directory for compiled CUDA runners.
    #[arg(long)]
    pub gpu_cache_dir: Option<PathBuf>,
    /// Compile CUDA runners in a temporary directory. Conflicts with --gpu-cache-dir.
    #[arg(long)]
    pub no_gpu_cache: bool,
}
#[derive(Debug, Args)]
pub(crate) struct CheckArgs {
    #[arg(value_name = "FILE_OR_DIR")]
    pub inputs: Vec<PathBuf>,
}
#[derive(Debug, Args)]
pub(crate) struct EmitArgs {
    #[command(flatten)]
    pub output: OutputArgs,
    #[arg(value_name = "FILE_OR_DIR")]
    pub inputs: Vec<PathBuf>,
}

#[derive(Debug, Default, PartialEq, Eq, Args)]
pub(crate) struct OutputArgs {
    /// Emit only this cell and its dependencies. Use a dotted Syl path for ambiguous names.
    #[arg(long, value_name = "NAME", conflicts_with = "instance")]
    pub top: Option<String>,
    /// Fix a nat or bool parameter on --top. Without bindings, emit a template.
    #[arg(long = "param", value_name = "K=V", conflicts_with = "instance")]
    pub params: Vec<String>,
    /// Write a single SystemVerilog file.
    #[arg(long = "out", value_name = "OUTPUT", conflicts_with = "out_dir")]
    pub out_path: Option<PathBuf>,
    /// Write one SystemVerilog file per module and a dependency-ordered filelist.
    #[arg(long, value_name = "DIR")]
    pub out_dir: Option<PathBuf>,
    /// Override `<out-dir>/filelist.f` (requires --out-dir).
    #[arg(long, value_name = "PATH")]
    pub filelist: Option<PathBuf>,
    /// Write a versioned JSON map of generated identifiers and Syl source locations.
    #[arg(long, value_name = "PATH")]
    pub source_map: Option<PathBuf>,
    /// Include Syl source locations in the SystemVerilog.
    #[arg(long)]
    pub source_comments: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum RunMode {
    Deps(crate::deps::Options),
    ImportSv(crate::import_sv::Options),
    Csr(crate::csr::CsrArgs),
    Capabilities(crate::capabilities::Options),
    Explain(crate::explain::Options),
    Init(PathBuf),
    Fmt(bool),
    Test(TestOptions),
    Case(PathBuf, Box<crate::case::Options>),
    Formal(Box<formal::Command>),
    Check(crate::instance::CheckOptions),
    Instance(crate::instance::Export),
    Fix(crate::fix::Options),
    Inspect(crate::inspect::Options),
    Emit(OutputArgs),
    Sim(Box<SimArgs>),
    Build(BuildOptions),
    Synth(SynthOptions),
    Report(ReportOptions),
    Trace(Box<crate::trace::TraceArgs>),
}
#[derive(Debug)]
pub(crate) struct CliInvocation {
    pub common: CommonArgs,
    pub mode: RunMode,
    pub inputs: Vec<PathBuf>,
}

#[cfg(test)]
#[path = "cli_tests.rs"]
mod tests;
