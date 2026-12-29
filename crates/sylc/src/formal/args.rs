//! CLI options live here so proof and replay share project loading and diagnostics.
use clap::{Args, ValueEnum};
use serde::Serialize;
use std::path::PathBuf;

#[derive(Debug, PartialEq, Eq, Args)]
#[command(group(clap::ArgGroup::new("selected").args(["top", "instance"]).required(true)))]
pub(crate) struct Target {
    /// Top cell name or canonical Syl path.
    #[arg(long)]
    pub top: Option<String>,
    /// Bind a top-level nat or bool parameter.
    #[arg(long = "param", value_name = "K=V", conflicts_with = "instance")]
    pub params: Vec<String>,
    /// Print a versioned result to stdout. Diagnostics still go to stderr.
    #[arg(long)]
    pub json: bool,
}

impl Target {
    /// Keep the original spelling in proof reports and witness identity.
    pub fn name<'a>(&'a self, design: &'a syl_sim::SimDesign) -> &'a str {
        self.top
            .as_deref()
            .unwrap_or(&design.instances[0].source.path)
    }
}

#[derive(Debug, PartialEq, Eq, Args)]
pub(crate) struct Options {
    #[command(flatten)]
    pub target: Target,
    /// Number of sampled rising edges, including reset.
    #[arg(long, default_value_t = 16, value_parser = clap::value_parser!(u32).range(1..))]
    pub depth: u32,
    /// Assert the synchronous reset for N initial edges, then release it (default 1 if present).
    #[arg(long, value_name = "N")]
    pub reset_cycles: Option<u32>,
    /// Constrain an input Stream to hold valid and payload after a stall. Repeatable.
    #[arg(long = "assume-stream", value_name = "SINK")]
    pub assume_streams: Vec<String>,
    /// SMT solver on PATH (yices uses yices-smt2).
    #[arg(long, value_enum, default_value_t = Solver::Yices)]
    pub solver: Solver,
    /// Wall-clock timeout for the entire SymbiYosys job, in seconds.
    #[arg(long, default_value_t = 60, value_parser = clap::value_parser!(u32).range(1..))]
    pub timeout: u32,
    /// New directory for the reproducible SBY project, logs and result.json.
    /// Defaults to a fresh directory under target/syl-formal.
    #[arg(long, value_name = "DIR")]
    pub out_dir: Option<PathBuf>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Solver {
    Yices,
    Z3,
}

impl Solver {
    pub fn name(self) -> &'static str {
        match self {
            Self::Yices => "yices",
            Self::Z3 => "z3",
        }
    }

    pub fn executable(self) -> &'static str {
        match self {
            Self::Yices => "yices-smt2",
            Self::Z3 => "z3",
        }
    }
}

#[derive(Debug, PartialEq, Eq, Args)]
pub(crate) struct ProveOptions {
    #[command(flatten)]
    pub options: Options,
    /// Only check the bounded prefix. A pass is not an induction proof.
    #[arg(long)]
    pub bmc: bool,
}

#[derive(Debug, PartialEq, Eq, Args)]
pub(crate) struct CoverOptions {
    #[command(flatten)]
    pub options: Options,
    /// Reach a high value on a single-bit top output after reset.
    #[arg(long, value_name = "OUTPUT", conflicts_with = "cover_stream")]
    pub goal: Option<String>,
    /// Reach an output Stream stall followed by a transfer on the next edge.
    #[arg(long, value_name = "SOURCE")]
    pub cover_stream: Option<String>,
}

#[derive(Debug, PartialEq, Eq, Args)]
pub(crate) struct ReplayOptions {
    #[command(flatten)]
    pub target: Target,
    /// Standalone counterexample.json produced by a failed proof or bounded check.
    #[arg(long, value_name = "PATH")]
    pub witness: PathBuf,
    /// Save the shortest failing prefix as a sylc sim --stimulus JSON array.
    #[arg(long, value_name = "PATH")]
    pub stimulus_out: Option<PathBuf>,
    /// Write a native waveform through the failing sample.
    #[arg(long, value_name = "PATH")]
    pub vcd: Option<PathBuf>,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Command {
    Prove(ProveOptions),
    Cover(CoverOptions),
    Replay(ReplayOptions),
}

impl Command {
    pub fn target(&self) -> &Target {
        match self {
            Self::Prove(p) => &p.options.target,
            Self::Cover(c) => &c.options.target,
            Self::Replay(r) => &r.target,
        }
    }
}
