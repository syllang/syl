use super::{Formal, Mode, Property, target::Target};
use crate::{Error, Result, error::protocol};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{path::PathBuf, process::Output};

/// Solver outcome. A bounded pass does not establish an induction proof.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    /// An induction proof succeeded.
    Proved,
    /// All sampled assertions held within the requested depth.
    Bounded,
    /// A witness reached the goal.
    Covered,
    /// The solver found an assertion violation.
    Failed,
    /// No witness reached the goal within the bound.
    Unreached,
    /// The solver could not decide.
    Unknown,
    /// The solver job timed out.
    Timeout,
    /// A required tool was absent.
    MissingTool,
    /// The engine failed or produced inconsistent evidence.
    Error,
}

/// The first assertion violation seen by the native simulator.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Violation {
    /// Failing rising edge.
    pub cycle: u64,
    /// Qualified assertion path or named property.
    pub path: String,
    /// Declaring module, or the generated host properties file.
    pub module: String,
    /// Identity of the external property set, when applicable.
    pub properties_sha256: Option<String>,
    /// Diagnostic attached to the assertion.
    pub message: String,
}

/// A solver witness confirmed by the native simulator.
#[derive(Debug, Clone)]
pub struct Counterexample {
    /// Portable counterexample JSON file.
    pub witness: PathBuf,
    /// Native stimulus prefix.
    pub stimulus: PathBuf,
    /// Identity of the observed failure.
    pub failure: Violation,
}

/// The native simulator's independent verdict on a solver failure.
#[derive(Debug, Clone)]
pub enum NativeReplay {
    /// The witness produced the same first violation.
    Reproduced(Counterexample),
    /// The compiler was unable to confirm the violation natively.
    Unavailable(String),
}

/// Completed solver job. Use [`Report::require`] when a specific status is required.
#[derive(Debug, Clone)]
#[must_use = "check the status or call require()"]
pub struct Report {
    /// Solver result.
    pub status: Status,
    /// Absolute path to the job directory.
    pub out_dir: PathBuf,
    /// High-level outcome reported by the compiler.
    pub message: String,
    /// Diagnostics emitted by the CLI, including assertion source locations.
    pub stderr: String,
    /// Native replay of a solver failure, when attempted.
    pub native_replay: Option<NativeReplay>,
    /// Complete versioned JSON report.
    pub raw: Value,
}

impl Report {
    /// Require a particular outcome. A failed check keeps the artifact path in its error.
    pub fn require(&self, expected: Status) -> Result<()> {
        if self.status == expected {
            return Ok(());
        }
        Err(Error::Verdict(format!(
            "wanted {expected:?}, got {:?} in {}: {}\n{}",
            self.status,
            self.out_dir.display(),
            self.message,
            self.stderr
        )))
    }

    /// Require a solver assertion violation reproduced by native replay.
    pub fn counterexample(&self) -> Result<&Counterexample> {
        self.require(Status::Failed)?;
        match &self.native_replay {
            Some(NativeReplay::Reproduced(example)) => Ok(example),
            Some(NativeReplay::Unavailable(why)) => Err(Error::Verdict(format!(
                "native replay unavailable in {}: {why}",
                self.out_dir.display()
            ))),
            None => Err(protocol("missing native replay result")),
        }
    }
}

/// Outcome of a standalone counterexample replay.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ReplayStatus {
    /// Same first failure at the same sample.
    Reproduced,
    /// The observed failure differed or was absent.
    Mismatch,
    /// The witness was invalid for this target.
    Invalid,
    /// An engine or I/O error interrupted replay.
    Error,
}

/// Standalone replay result, including failed attempts.
#[derive(Debug, Clone)]
#[must_use = "check the status or call reproduced()"]
pub struct ReplayReport {
    /// Whether the failure was observed again.
    pub status: ReplayStatus,
    /// First failure on an exact reproduction.
    pub failure: Option<Violation>,
    /// CLI diagnostics on stderr.
    pub stderr: String,
    /// Complete versioned JSON report.
    pub raw: Value,
}

impl ReplayReport {
    /// Require the same first violation as the witness.
    pub fn reproduced(&self) -> Result<&Violation> {
        self.failure.as_ref().ok_or_else(|| {
            Error::Verdict(format!(
                "witness replay {:?}: {}\n{}",
                self.status, self.raw["message"], self.stderr
            ))
        })
    }
}

fn parse(target: Target<'_>, result: &Output, mode: &str) -> Result<Value> {
    let report: Value = crate::json::parse(&result.stdout).map_err(|e| {
        protocol(format!(
            "invalid {mode} JSON: {e}\n{}",
            String::from_utf8_lossy(&result.stderr)
        ))
    })?;
    let top = report["top"]
        .as_str()
        .ok_or_else(|| protocol("missing target"))?;
    if report["schema_version"] != 1 || report["mode"] != mode {
        return Err(protocol(format!("incompatible {mode} report for {top}")));
    }
    target.check(&report, mode != "replay")?;
    Ok(report)
}

fn check_exit(out: &Output, success: bool) -> Result<String> {
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    if success != out.status.success() {
        return Err(protocol(format!(
            "status disagrees with exit code {}: {stderr}",
            out.status
        )));
    }
    Ok(stderr)
}

fn text<'a>(raw: &'a Value, key: &str) -> Result<&'a str> {
    raw[key]
        .as_str()
        .ok_or_else(|| protocol(format!("missing {key}")))
}

// A successful exit alone cannot identify which job the tool checked.
fn verify_job(
    job: &Formal<'_>,
    mode: Mode<'_>,
    properties: Option<&Value>,
    raw: &Value,
) -> Result<()> {
    let goal = match mode {
        Mode::Prove | Mode::Bmc => Value::Null,
        Mode::Output(port) => json!({"kind":"output_high","port":port}),
        Mode::Stream(stream) => json!({"kind":"stall_then_transfer","stream":stream}),
        Mode::Named => {
            let name = job
                .properties
                .iter()
                .find_map(Property::cover_name)
                .ok_or_else(|| protocol("missing cover property"))?;
            json!({"kind":"property","name":name})
        }
    };
    if raw.get("properties") != properties || raw.get("goal") != Some(&goal) {
        return Err(protocol("formal properties or cover goal changed"));
    }
    if raw["depth"] != job.depth
        || raw["solver"] != job.solver.name()
        || raw["timeout_seconds"] != job.timeout
    {
        return Err(protocol("formal depth, solver or timeout changed"));
    }
    let env = &raw["environment"];
    let mut streams = job.streams.clone();
    streams.sort_unstable();
    if env["hold_valid_and_payload_after_stall"] != json!(streams) {
        return Err(protocol("formal stream assumptions changed"));
    }
    let reset = env
        .get("synchronous_reset")
        .ok_or_else(|| protocol("missing reset policy"))?;
    if reset.is_null() {
        if job.reset_cycles.unwrap_or(0) != 0 {
            return Err(protocol("missing requested reset"));
        }
    } else if reset["cycles"] != job.reset_cycles.unwrap_or(1) {
        return Err(protocol("formal reset length changed"));
    }
    let assertions: Vec<&str> =
        serde::Deserialize::deserialize(&raw["assertions"]).map_err(protocol)?;
    if assertions.iter().any(|path| path.is_empty())
        || (mode.name() != "cover" && assertions.is_empty())
    {
        return Err(protocol("missing formal assertions"));
    }
    // Syl assertions have hierarchical paths ending in assert[index].
    // A host assertion is encoded as property.<identifier>.
    let host = assertions
        .iter()
        .filter_map(|path| path.strip_prefix("property."))
        .filter(|name| name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'));
    if !host.eq(job.properties.iter().filter_map(Property::assertion_name)) {
        return Err(protocol("formal assertion list changed"));
    }
    Ok(())
}

pub(super) fn job(
    job: &Formal<'_>,
    target: Target<'_>,
    out: Output,
    mode: Mode<'_>,
    properties: Option<&Value>,
) -> Result<Report> {
    let raw = parse(target, &out, mode.name())?;
    verify_job(job, mode, properties, &raw)?;
    let status: Status = serde_json::from_value(raw["status"].clone()).map_err(protocol)?;
    if !match status {
        Status::Proved => mode.name() == "prove",
        Status::Bounded => mode.name() == "bmc",
        Status::Covered | Status::Unreached => mode.name() == "cover",
        _ => true,
    } {
        return Err(protocol(format!("inconsistent {} status", mode.name())));
    }
    let stderr = check_exit(
        &out,
        matches!(status, Status::Proved | Status::Bounded | Status::Covered),
    )?;
    let out_dir = job.design.absolute(text(&raw, "out_dir")?)?;
    if let Some(requested) = &job.out_dir
        && job.design.absolute(requested)? != out_dir
    {
        return Err(protocol("formal output directory changed"));
    }
    let native_replay = if status == Status::Failed {
        let native = &raw["native_replay"];
        Some(match text(native, "status")? {
            "reproduced" => {
                if native["failure"].get("properties_sha256") != raw.get("properties_sha256") {
                    return Err(protocol("native replay property set changed"));
                }
                NativeReplay::Reproduced(Counterexample {
                    witness: out_dir.join(text(native, "counterexample")?),
                    stimulus: out_dir.join(text(native, "stimulus")?),
                    failure: serde_json::from_value(native["failure"].clone()).map_err(protocol)?,
                })
            }
            "unavailable" => NativeReplay::Unavailable(text(native, "message")?.to_owned()),
            other => return Err(protocol(format!("unexpected native replay status {other}"))),
        })
    } else {
        None
    };
    Ok(Report {
        status,
        out_dir,
        message: text(&raw, "message")?.to_owned(),
        native_replay,
        stderr,
        raw,
    })
}

pub(super) fn replay(target: Target<'_>, out: Output) -> Result<ReplayReport> {
    let raw = parse(target, &out, "replay")?;
    let status: ReplayStatus = serde_json::from_value(raw["status"].clone()).map_err(protocol)?;
    let reproduced = status == ReplayStatus::Reproduced;
    let stderr = check_exit(&out, reproduced)?;
    let failure = reproduced
        .then(|| serde_json::from_value(raw["failure"].clone()).map_err(protocol))
        .transpose()?;
    Ok(ReplayReport {
        status,
        failure,
        stderr,
        raw,
    })
}
