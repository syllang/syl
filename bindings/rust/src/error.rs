use std::{fmt, io, time::Duration};
use thiserror::Error;

/// Result type shared by simulation and formal tests.
pub type Result<T> = std::result::Result<T, Error>;

/// Details of a rejected request or a simulation failure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    /// `invalid`, `runtime`, `assertion` or `mismatch`.
    pub code: String,
    /// Diagnostic emitted by the simulator.
    pub message: String,
    /// The phase where the problem was detected.
    pub phase: String,
    /// Step reported by the simulator.
    pub step: u64,
    /// Number of committed rising-edge groups.
    pub cycle: u64,
    /// Attempted rising edge for an assertion that stopped before commit.
    pub attempted_cycle: Option<u64>,
    /// Whether the simulator terminated after this failure.
    pub terminal: bool,
    /// Signal name or assertion path when supplied by the simulator.
    pub path: Option<String>,
    /// Expected four-state bits for a mismatch.
    pub expected: Option<String>,
    /// Observed four-state bits for a mismatch.
    pub actual: Option<String>,
    /// All fields of the original error object, including additional source details.
    pub details: serde_json::Value,
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} at step {}, cycle {} ({}): {}",
            self.code, self.step, self.cycle, self.phase, self.message
        )?;
        if let Some(location) = self.details.get("location")
            && let Some(uri) = location["uri"].as_str()
        {
            write!(f, " [{uri}")?;
            if let (Some(line), Some(col)) =
                (location["line"].as_u64(), location["column"].as_u64())
            {
                write!(f, ":{line}:{col}")?;
            }
            write!(f, "]")?;
        }
        Ok(())
    }
}

/// Failures from the SDK or the selected toolchain.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum Error {
    /// Bad option, signal value, or expression.
    #[error("invalid input: {0}")]
    Invalid(String),
    /// The bits contained X or Z where a known integer was required.
    #[error("unknown or high impedance bits in {0}")]
    Unknown(String),
    /// The value cannot be represented by the requested integer type.
    #[error("value does not fit in {0} bits")]
    Overflow(u32),
    /// Tool startup, file access or transport error.
    #[error(transparent)]
    Io(#[from] io::Error),
    /// The CLI failed before producing a usable report.
    #[error("sylc exited with {status}: {stderr}")]
    Process {
        /// Operating system exit status or signal.
        status: String,
        /// Captured diagnostics.
        stderr: String,
    },
    /// The tool emitted a malformed or incompatible response.
    #[error("sylc protocol: {0}")]
    Protocol(String),
    /// A server-side simulation problem. Only validation errors allow retry.
    #[error("{0}")]
    Simulation(Box<Failure>),
    /// An interactive operation exceeded the per-request deadline.
    #[error("sylc did not respond within {0:?}")]
    Timeout(Duration),
    /// The test's bounded wait did not succeed.
    #[error("condition did not hold after {steps} pulses (cycle {cycle})")]
    Wait {
        /// Number of clock pulses attempted.
        steps: u32,
        /// Number of rising-edge groups committed by the simulator.
        cycle: u64,
    },
    /// Attempted to use a terminated simulator.
    #[error("the simulation session has ended")]
    Closed,
    /// The stored trace is incomplete or a response differed.
    #[error("trace could not be reproduced: {0}")]
    Recording(String),
    /// A formal or witness check did not return the required outcome.
    #[error("unexpected verification outcome: {0}")]
    Verdict(String),
}

impl Error {
    /// Retrieve a simulation failure without losing its context.
    pub fn failure(&self) -> Option<&Failure> {
        match self {
            Self::Simulation(f) => Some(f),
            _ => None,
        }
    }
}

pub(crate) fn protocol(message: impl fmt::Display) -> Error {
    Error::Protocol(message.to_string())
}
