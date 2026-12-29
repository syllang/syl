//! Normalize the two replay protocols before selecting a project instance.
use crate::{cli::RunMode, formal::args as formal};
use clap::{ArgGroup, Args};
use std::path::PathBuf;

#[derive(Debug, Args)]
#[command(group(ArgGroup::new("evidence").args(["case", "witness"]).required(true)))]
pub(crate) struct ReplayArgs {
    /// Portable test case produced by test --case-out.
    #[arg(long, value_name = "PATH", conflicts_with = "instance")]
    case: Option<PathBuf>,
    /// Standalone counterexample.json produced by a failed proof or bounded check.
    #[arg(long, value_name = "PATH")]
    witness: Option<PathBuf>,
    #[command(flatten)]
    options: Options,
}

#[derive(Debug, PartialEq, Eq, Args)]
pub(crate) struct Options {
    /// Select a witness top or check the top already bound by a test case.
    #[arg(long, required_unless_present_any = ["case", "instance"], conflicts_with = "instance")]
    pub top: Option<String>,
    /// Bind a witness parameter or check an effective test case parameter.
    #[arg(long = "param", value_name = "K=V", conflicts_with = "instance")]
    pub params: Vec<String>,
    /// Compare the case on edited design sources. A changed input cannot reproduce a case.
    #[arg(long, requires = "case", conflicts_with = "witness")]
    pub compare_source: bool,
    /// Print a versioned result to stdout. Diagnostics still go to stderr.
    #[arg(long)]
    pub json: bool,
    /// Save the verified prefix as a sylc sim --stimulus JSON array.
    #[arg(long, value_name = "PATH")]
    pub stimulus_out: Option<PathBuf>,
    /// Write a native waveform through the verified failing sample.
    #[arg(long, value_name = "PATH")]
    pub vcd: Option<PathBuf>,
}

impl ReplayArgs {
    pub(crate) fn into_mode(self) -> Result<RunMode, String> {
        let args = self.options;
        if let Some(path) = self.case {
            return Ok(RunMode::Case(path, Box::new(args)));
        }
        let options = formal::ReplayOptions {
            target: formal::Target {
                top: args.top,
                params: args.params,
                json: args.json,
            },
            witness: self.witness.ok_or("missing --case or --witness")?,
            stimulus_out: args.stimulus_out,
            vcd: args.vcd,
        };
        Ok(RunMode::Formal(Box::new(formal::Command::Replay(options))))
    }
}
