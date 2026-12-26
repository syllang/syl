use clap::builder::{PossibleValuesParser, TypedValueParser};
use clap::{Args, Parser, Subcommand, ValueEnum};
use std::ffi::OsString;
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, ValueEnum)]
pub(crate) enum DiagnosticsFormat {
    #[default]
    Human,
    Json,
}

#[derive(Debug, Args)]
pub(crate) struct CommonArgs {
    #[arg(long = "manifest", value_name = "PATH", global = true)]
    pub manifest: Option<PathBuf>,
    #[arg(long = "std-root", value_name = "PATH", global = true)]
    pub std_roots: Vec<PathBuf>,
    /// Disable implicit standard library discovery (explicit roots still work).
    #[arg(long, global = true)]
    pub no_std: bool,
    #[arg(long = "package-root", value_name = "PATH", global = true)]
    pub package_roots: Vec<PathBuf>,
    #[arg(long = "diagnostics-format", value_enum, default_value_t = DiagnosticsFormat::Human, global = true)]
    pub diagnostics_format: DiagnosticsFormat,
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

#[derive(Debug, Subcommand)]
pub(crate) enum SylcCommand {
    /// Type-check and run elaboration DRC without emitting SystemVerilog.
    Check(CheckArgs),
    /// Create a project in the current directory or at PATH.
    Init {
        #[arg(default_value = ".")]
        path: PathBuf,
    },
    /// Create a project at PATH.
    New { path: PathBuf },
    /// Format Syl sources recursively.
    Fmt {
        #[arg(long)]
        check: bool,
        #[command(flatten)]
        files: CheckArgs,
    },
    /// Simulate self-contained Test* and test_* cells.
    Test {
        #[command(flatten)]
        options: TestOptions,
        #[command(flatten)]
        files: CheckArgs,
    },
    /// Simulate a single trace or a deterministic batch.
    Sim(SimArgs),
    /// Check and emit SystemVerilog to stdout or --out.
    Emit(EmitArgs),
}
#[derive(Debug, PartialEq, Eq, Args)]
pub(crate) struct TestOptions {
    /// Clock cycles after reset.
    #[arg(long, default_value_t = 16, value_parser=clap::value_parser!(u64).range(1..))]
    pub cycles: u64,
    #[arg(long, default_value_t = 1)]
    pub reset_cycles: u64,
    /// Only run cells whose names contain this substring.
    #[arg(long)]
    pub filter: Option<String>,
    #[arg(long)]
    pub json: bool,
}

fn cpu_mode_parser() -> impl TypedValueParser<Value = syl_sim::CpuSimdMode> {
    PossibleValuesParser::new(["auto", "batch", "family"]).map(|name| match name.as_str() {
        "batch" => syl_sim::CpuSimdMode::Batch,
        "family" => syl_sim::CpuSimdMode::Family,
        _ => syl_sim::CpuSimdMode::Auto,
    })
}

#[derive(Debug, PartialEq, Eq, Args)]
pub(crate) struct SimArgs {
    pub input: PathBuf,
    #[arg(long)]
    pub top: String,
    /// Number of automatic clock cycles, including the reset cycle.
    #[arg(long, conflicts_with = "stimulus", default_value_t = 1)]
    pub cycles: u64,
    #[arg(long = "param", value_name = "K=V")]
    pub params: Vec<String>,
    /// Overlay readmemh data before simulation (repeatable).
    #[arg(long = "mem-init", value_name = "MEMORY=FILE")]
    pub mem_init: Vec<String>,
    /// JSON array of steps with drive, clocks and expect fields.
    #[arg(long)]
    pub stimulus: Option<PathBuf>,
    #[arg(long)]
    pub vcd: Option<PathBuf>,
    #[arg(long)]
    pub strict_unique: bool,
    /// Reject X or Z on a top output after a stimulus step or automatic cycle.
    #[arg(long)]
    pub fail_on_x: bool,
    /// Simulation backend (default auto).
    #[arg(long,value_parser=["auto","cpu-ref","cpu-simd","cpu-jit","gpu-cuda"])]
    pub backend: Option<String>,
    /// Number of independent deterministic trajectories (default 1).
    #[arg(long)]
    pub batch: Option<usize>,
    /// Base seed for deterministic stimuli (default 0).
    #[arg(long)]
    pub seed: Option<u64>,
    /// Number of CPU SIMD host workers.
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
    /// Compile CUDA runners in a temporary directory.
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
    /// Write a single SystemVerilog file.
    #[arg(long = "out", value_name = "OUTPUT", conflicts_with = "out_dir")]
    pub out_path: Option<PathBuf>,
    /// Write one SystemVerilog file per module and a dependency-ordered filelist.
    #[arg(long, value_name = "DIR")]
    pub out_dir: Option<PathBuf>,
    /// Set the filelist path (defaults to `<out-dir>/filelist.f`).
    #[arg(long, value_name = "PATH")]
    pub filelist: Option<PathBuf>,
    /// Include Syl source locations in the SystemVerilog.
    #[arg(long)]
    pub source_comments: bool,
}
impl OutputArgs {
    fn merge(self, other: Self) -> Result<Self, String> {
        fn path(
            a: Option<PathBuf>,
            b: Option<PathBuf>,
            flag: &str,
        ) -> Result<Option<PathBuf>, String> {
            if a.is_some() && b.is_some() {
                return Err(format!("{flag} was specified more than once"));
            }
            Ok(a.or(b))
        }
        Ok(Self {
            out_path: path(self.out_path, other.out_path, "--out")?,
            out_dir: path(self.out_dir, other.out_dir, "--out-dir")?,
            filelist: path(self.filelist, other.filelist, "--filelist")?,
            source_comments: self.source_comments || other.source_comments,
        })
    }
    fn validate(&self) -> Result<(), String> {
        if self.out_path.is_some() && self.out_dir.is_some() {
            return Err("--out and --out-dir are mutually exclusive".into());
        }
        if self.filelist.is_some() && self.out_dir.is_none() {
            return Err("--filelist requires --out-dir".into());
        }
        Ok(())
    }
}
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum RunMode {
    Init(PathBuf),
    Fmt(bool),
    Test(TestOptions),
    Check,
    Emit(OutputArgs),
    Sim(Box<SimArgs>),
}
#[derive(Debug)]
pub(crate) struct CliInvocation {
    pub common: CommonArgs,
    pub mode: RunMode,
    pub inputs: Vec<PathBuf>,
}
impl SylcApp {
    pub(crate) fn parse() -> Self {
        Self::try_parse_from(std::env::args_os()).unwrap_or_else(|error| error.exit())
    }

    pub(crate) fn try_parse_from<I, T>(args: I) -> Result<Self, clap::Error>
    where
        I: IntoIterator<Item = T>,
        T: Into<OsString> + Clone,
    {
        let args: Vec<OsString> = args.into_iter().map(Into::into).collect();
        let args = explicit_option_values(&args);
        let mut app = <Self as Parser>::try_parse_from(&args)?;
        // Clap propagates the deepest global value back to its parents, replacing
        // earlier occurrences even for Append. Recover only these validated,
        // repeatable options so roots on both sides retain declaration order.
        let roots = <Self as Parser>::try_parse_from(root_options(&args))?;
        app.common.std_roots = roots.common.std_roots;
        app.common.package_roots = roots.common.package_roots;
        Ok(app)
    }

    pub(crate) fn into_invocation(self) -> Result<CliInvocation, String> {
        if matches!(
            self.command,
            Some(
                SylcCommand::Init { .. }
                    | SylcCommand::New { .. }
                    | SylcCommand::Fmt { .. }
                    | SylcCommand::Test { .. }
            )
        ) && (self.legacy.output != OutputArgs::default() || !self.legacy.inputs.is_empty())
        {
            return Err("unexpected emit arguments before subcommand".into());
        }
        let (mode, inputs) = match self.command {
            Some(SylcCommand::Init { path } | SylcCommand::New { path }) => {
                (RunMode::Init(path), Vec::new())
            }
            Some(SylcCommand::Fmt { check, files }) => (RunMode::Fmt(check), files.inputs),
            Some(SylcCommand::Test { options, files }) => (RunMode::Test(options), files.inputs),
            Some(SylcCommand::Sim(args)) => {
                if self.legacy.output != OutputArgs::default() || !self.legacy.inputs.is_empty() {
                    return Err("unexpected emit arguments before sim".into());
                }
                let inputs = vec![args.input.clone()];
                (RunMode::Sim(Box::new(args)), inputs)
            }
            Some(SylcCommand::Check(args)) => {
                if self.legacy.output != OutputArgs::default() {
                    return Err("output options are only valid for `emit`".into());
                }
                if !self.legacy.inputs.is_empty() {
                    return Err("unexpected positional arguments before `check`".into());
                }
                (RunMode::Check, args.inputs)
            }
            Some(SylcCommand::Emit(args)) => {
                if !self.legacy.inputs.is_empty() {
                    return Err("unexpected positional arguments before `emit`".into());
                }
                (
                    RunMode::Emit(self.legacy.output.merge(args.output)?),
                    args.inputs,
                )
            }
            None => (RunMode::Emit(self.legacy.output), self.legacy.inputs),
        };
        if let RunMode::Emit(output) = &mode {
            output.validate()?;
        }
        Ok(CliInvocation {
            common: self.common,
            mode,
            inputs,
        })
    }
}

fn explicit_option_values(args: &[OsString]) -> Vec<OsString> {
    let mut normalized: Vec<_> = args.first().cloned().into_iter().collect();
    let mut args = args.iter().skip(1).peekable();
    while let Some(arg) = args.next() {
        if arg == "--" {
            normalized.push(arg.clone());
            normalized.extend(args.cloned());
            break;
        }
        let mut arg = arg.clone();
        if matches!(
            arg.to_str(),
            Some(
                "--manifest"
                    | "--out-dir"
                    | "--filelist"
                    | "--out"
                    | "--std-root"
                    | "--package-root"
                    | "--diagnostics-format"
            )
        ) && let Some(value) = args.peek()
            && (!value.as_encoded_bytes().starts_with(b"-") || *value == "-")
        {
            // Subcommand precedence must not turn an option value such as
            // `--manifest check` into a command. Equals syntax disambiguates
            // required values while leaving clap to validate missing values.
            arg.push("=");
            arg.push(args.next().expect("peeked option value"));
        }
        normalized.push(arg);
    }
    normalized
}

fn root_options(args: &[OsString]) -> Vec<OsString> {
    std::iter::once(OsString::from("sylc"))
        .chain(
            args.iter()
                .skip(1)
                .take_while(|arg| *arg != "--")
                .filter(|arg| {
                    arg.as_encoded_bytes().starts_with(b"--std-root=")
                        || arg.as_encoded_bytes().starts_with(b"--package-root=")
                })
                .cloned(),
        )
        .collect()
}

#[cfg(test)]
#[path = "cli_tests.rs"]
mod tests;
