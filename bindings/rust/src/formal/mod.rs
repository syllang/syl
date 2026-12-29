//! Run a proof, a bounded check, a cover search or a native witness replay.
//!
//! A completed solver run produces a [`Report`] even if the engine found a
//! counterexample or could not prove the design. Check the exact [`Status`]
//! with [`Report::require`] to turn a result into a test assertion.
mod properties;
mod report;
mod target;

use crate::{Design, Error, Result};
pub use properties::{Expr, Property, bits, port, uint};
pub use report::{
    Counterexample, NativeReplay, ReplayReport, ReplayStatus, Report, Status, Violation,
};
use std::{
    path::{Path, PathBuf},
    process::{Command, Output},
};

/// Solver used by SymbiYosys.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Solver {
    /// Use `yices-smt2` (the compiler default).
    Yices,
    /// Use `z3`.
    Z3,
}

impl Solver {
    fn name(self) -> &'static str {
        match self {
            Self::Yices => "yices",
            Self::Z3 => "z3",
        }
    }
}

#[derive(Clone, Copy)]
enum Mode<'a> {
    Prove,
    Bmc,
    Output(&'a str),
    Stream(&'a str),
    Named,
}

impl Mode<'_> {
    fn name(self) -> &'static str {
        match self {
            Self::Prove => "prove",
            Self::Bmc => "bmc",
            _ => "cover",
        }
    }
}

/// A builder for a single formal job. Clone it to run several modes with
/// the same assumptions. Give each run its own output directory.
#[derive(Debug, Clone)]
#[must_use]
pub struct Formal<'a> {
    design: &'a Design,
    depth: u32,
    timeout: u32,
    reset_cycles: Option<u32>,
    streams: Vec<String>,
    solver: Solver,
    out_dir: Option<PathBuf>,
    properties: Vec<Property>,
}

impl<'a> Formal<'a> {
    pub(crate) fn new(design: &'a Design) -> Self {
        Self {
            design,
            depth: 16,
            timeout: 60,
            reset_cycles: None,
            streams: Vec::new(),
            solver: Solver::Yices,
            out_dir: None,
            properties: Vec::new(),
        }
    }

    /// Number of sampled rising edges, including reset (default 16).
    pub fn depth(mut self, depth: u32) -> Self {
        self.depth = depth;
        self
    }

    /// SymbiYosys job deadline in seconds (default 60).
    pub fn timeout(mut self, seconds: u32) -> Self {
        self.timeout = seconds;
        self
    }

    /// Number of synchronous reset edges at the beginning of the trace.
    pub fn reset_cycles(mut self, cycles: u32) -> Self {
        self.reset_cycles = Some(cycles);
        self
    }

    /// Require a stalled input stream to hold its valid bit and payload.
    pub fn assume_stream(mut self, sink: impl Into<String>) -> Self {
        self.streams.push(sink.into());
        self
    }

    /// Select the SMT solver.
    pub fn solver(mut self, solver: Solver) -> Self {
        self.solver = solver;
        self
    }

    /// Set a new directory for generated RTL, the solver job, logs and result.
    /// Paths are relative to [`Design::cwd`]. By default, `sylc` creates a fresh
    /// directory under `target/syl-formal` there.
    pub fn out_dir(mut self, path: impl AsRef<Path>) -> Self {
        self.out_dir = Some(path.as_ref().to_owned());
        self
    }

    /// Attach one host-defined property to this run.
    pub fn property(mut self, property: Property) -> Self {
        self.properties.push(property);
        self
    }

    /// Add a named assertion, e.g. `.assert("stable", port("q").eq(port("d").past()))`.
    pub fn assert(self, name: impl Into<String>, expr: Expr) -> Self {
        self.property(Property::assert(name, expr))
    }

    /// Add a named input assumption.
    pub fn assume(self, name: impl Into<String>, expr: Expr) -> Self {
        self.property(Property::assume(name, expr))
    }

    /// Run a k-induction proof.
    pub fn prove(self) -> Result<Report> {
        self.run(Mode::Prove)
    }

    /// Check the bounded prefix. A pass returns [`Status::Bounded`].
    pub fn bmc(self) -> Result<Report> {
        self.run(Mode::Bmc)
    }

    /// Search for a high value on a one-bit top output.
    pub fn cover(self, output: &str) -> Result<Report> {
        self.run(Mode::Output(output))
    }

    /// Search for an output stream stall followed by a transfer.
    pub fn cover_stream(self, source: &str) -> Result<Report> {
        self.run(Mode::Stream(source))
    }

    /// Search for a named host-defined cover goal.
    pub fn cover_named(self, name: impl Into<String>, expr: Expr) -> Result<Report> {
        self.property(Property::cover(name, expr))
            .cover_properties()
    }

    /// Search for the single cover goal added via [`Formal::property`].
    pub fn cover_properties(self) -> Result<Report> {
        self.run(Mode::Named)
    }

    fn run(self, mode: Mode<'_>) -> Result<Report> {
        if self.depth == 0 || self.timeout == 0 {
            return Err(Error::Invalid("depth and timeout must be positive".into()));
        }
        let mut cmd = self.design.command(if mode.name() == "cover" {
            "cover"
        } else {
            "prove"
        })?;
        match mode {
            Mode::Prove | Mode::Named => (),
            Mode::Bmc => {
                cmd.arg("--bmc");
            }
            Mode::Output(port) => {
                cmd.arg("--goal").arg(port);
            }
            Mode::Stream(stream) => {
                cmd.arg("--cover-stream").arg(stream);
            }
        }
        cmd.arg("--json")
            .arg("--depth")
            .arg(self.depth.to_string())
            .arg("--timeout")
            .arg(self.timeout.to_string())
            .arg("--solver")
            .arg(self.solver.name());
        if let Some(cycles) = self.reset_cycles {
            cmd.arg("--reset-cycles").arg(cycles.to_string());
        }
        for stream in &self.streams {
            cmd.arg("--assume-stream").arg(stream);
        }
        if let Some(path) = &self.out_dir {
            cmd.arg("--out-dir").arg(path);
        }

        let document = properties::document(&self.properties)?;
        let mut file;
        if let Some(properties) = &document {
            file = tempfile::NamedTempFile::new()?;
            serde_json::to_writer(file.as_file_mut(), properties)
                .map_err(crate::error::protocol)?;
            cmd.arg("--properties").arg(file.path().canonicalize()?);
        }
        let target = target::Target::bind(self.design)?;
        report::job(&self, target, run(&mut cmd)?, mode, document.as_ref())
    }
}

/// Configure a native replay of a formal solver counterexample.
#[derive(Debug, Clone)]
#[must_use]
pub struct Replay<'a> {
    design: &'a Design,
    witness: PathBuf,
    vcd: Option<PathBuf>,
    stimulus: Option<PathBuf>,
}

impl<'a> Replay<'a> {
    pub(crate) fn new(design: &'a Design, witness: &Path) -> Self {
        Self {
            design,
            witness: witness.to_owned(),
            vcd: None,
            stimulus: None,
        }
    }

    /// Export the native waveform through the first failing sample.
    pub fn vcd(mut self, path: impl AsRef<Path>) -> Self {
        self.vcd = Some(path.as_ref().to_owned());
        self
    }

    /// Export the verified prefix for `sylc sim --stimulus`.
    pub fn stimulus_out(mut self, path: impl AsRef<Path>) -> Self {
        self.stimulus = Some(path.as_ref().to_owned());
        self
    }

    /// Run the replay and check [`ReplayReport::status`].
    pub fn run(self) -> Result<ReplayReport> {
        let mut cmd = self.design.command("replay")?;
        cmd.arg("--json").arg("--witness").arg(self.witness);
        if let Some(path) = self.vcd {
            cmd.arg("--vcd").arg(path);
        }
        if let Some(path) = self.stimulus {
            cmd.arg("--stimulus-out").arg(path);
        }
        let target = target::Target::bind(self.design)?;
        report::replay(target, run(&mut cmd)?)
    }
}

fn run(cmd: &mut Command) -> Result<Output> {
    let output = cmd.output()?;
    if !matches!(output.status.code(), Some(0 | 1)) || output.stdout.is_empty() {
        return Err(Error::Process {
            status: output.status.to_string(),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        });
    }
    Ok(output)
}
