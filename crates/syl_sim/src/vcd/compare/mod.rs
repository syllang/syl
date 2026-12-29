//! Streaming, exact four-state comparison for two VCD readers.
//!
//! A successful comparison has at least one paired sample. Each output holds
//! the first differing sample or the last paired sample if the inputs agree.
//! Timestamps stay integral, even when conversion to femtoseconds exceeds u64.

mod engine;
mod stream;

use super::{VcdId, VcdReader};
use crate::Value;
use std::{collections::BTreeMap, fmt, io};

/// Default budget in bytes for expanded output values and packed history.
pub const DEFAULT_VALUE_BYTES: u64 = 64 * 1024 * 1024;

/// Pair a unique logical name with exact, scope-qualified paths in both
/// recordings. The left and right paths can be unrelated and may alias
/// other signals on either side.
#[derive(Clone, Copy, Debug)]
pub struct Signal<'a> {
    pub path: &'a str,
    pub left: &'a str,
    pub right: &'a str,
}

/// Sampling phase and, for edge alignment, the two raw clock paths.
#[derive(Clone, Copy, Debug, Default)]
pub enum Alignment<'a> {
    /// Merge settled times. Equal timescales, including two absent scales,
    /// use raw ticks. Distinct known scales are converted to femtoseconds.
    #[default]
    Time,
    /// Merge tick numbers without interpreting the timescales.
    Tick,
    /// Pair settled 0 to 1 transitions of the named left and right clocks.
    Rising(&'a str, &'a str),
    /// Pair settled 1 to 0 transitions of the named left and right clocks.
    Falling(&'a str, &'a str),
}

/// By default compare every signal at merged times and retain two samples
/// on either side of a difference.
#[derive(Clone, Copy, Debug)]
pub struct Options<'a> {
    /// Empty selects every declaration by exact path in both recordings.
    pub signals: &'a [Signal<'a>],
    pub alignment: Alignment<'a>,
    /// Samples to retain on each side of a mismatch, from 0 through 64.
    pub context: u16,
    /// Charge one byte per displayed bit, including aliases and mismatch
    /// samples, plus packed history slots. Duration is independent of this limit.
    pub max_value_bytes: u64,
}

impl<'a> Options<'a> {
    /// Use an explicit alignment and logical selection with the default
    /// context and value budget. Pass an empty slice for matching raw paths.
    pub fn new(alignment: Alignment<'a>, signals: &'a [Signal<'a>]) -> Self {
        Self {
            alignment,
            signals,
            ..Default::default()
        }
    }
}

impl Default for Options<'_> {
    fn default() -> Self {
        Self {
            signals: &[],
            alignment: Alignment::Time,
            context: 2,
            max_value_bytes: DEFAULT_VALUE_BYTES,
        }
    }
}

/// Unit of a comparison's aligned times and terminal positions.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Unit {
    Tick,
    Femtosecond,
    RisingEdge,
    FallingEdge,
}

impl fmt::Display for Unit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Unit::Tick => "tick",
            Unit::Femtosecond => "fs",
            Unit::RisingEdge => "rising_edge",
            Unit::FallingEdge => "falling_edge",
        })
    }
}

/// Full terminal times or edge counts, including any unpaired tail.
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
#[non_exhaustive]
pub struct Coverage {
    pub unit: Unit,
    pub samples: u128,
    pub left: u128,
    pub right: u128,
}

impl Coverage {
    pub fn complete(&self) -> bool {
        self.left == self.right
    }
}

/// Values of the mismatching path at one aligned position.
#[derive(Debug)]
#[non_exhaustive]
pub struct Sample {
    /// Merged time or one-based edge ordinal.
    pub time: u128,
    /// Most recent settled timestamp on each input at this aligned time.
    pub left_tick: u64,
    pub right_tick: u64,
    pub left: Value,
    pub right: Value,
}

/// The first differing sample and its bounded context.
#[derive(Debug)]
#[non_exhaustive]
pub struct Mismatch {
    /// Lexically first differing logical path at this sample.
    pub path: String,
    pub sample: Sample,
    /// Includes the differing sample in chronological order.
    pub context: Vec<Sample>,
}

/// Validated result. A difference can occur before an unpaired tail.
/// Equality always covers both recordings in the selected alignment.
#[derive(Debug)]
#[non_exhaustive]
pub struct Comparison {
    pub coverage: Coverage,
    /// Inclusive first and last ticks of each recording.
    pub left_range: (u64, u64),
    pub right_range: (u64, u64),
    /// Original ticks at the mismatch or the last paired sample.
    pub left_tick: u64,
    pub right_tick: u64,
    pub mismatch: Option<Mismatch>,
    pairs: Vec<Pair>,
    left: BTreeMap<VcdId, Value>,
    right: BTreeMap<VcdId, Value>,
}

impl Comparison {
    /// Settled values in logical path order. Aliases share packed storage.
    pub fn signals(&self) -> impl ExactSizeIterator<Item = (&str, &Value, &Value)> {
        self.pairs.iter().map(|pair| {
            (
                pair.path.as_str(),
                &self.left[&pair.left],
                &self.right[&pair.right],
            )
        })
    }
}

#[derive(Debug)]
struct Pair {
    path: String,
    left: VcdId,
    right: VcdId,
}

struct Budget {
    limit: u64,
    remaining: u64,
}

impl Budget {
    fn signals(&mut self, bytes: u64) -> Result<(), Error> {
        self.remaining = self
            .remaining
            .checked_sub(bytes)
            .ok_or(Error::SignalLimit(self.limit))?;
        Ok(())
    }

    fn comparison(&mut self, bytes: u64) -> Result<(), Error> {
        self.remaining = self
            .remaining
            .checked_sub(bytes)
            .ok_or(Error::ComparisonLimit(self.limit))?;
        Ok(())
    }
}

/// Failures that prevent a comparison. A value mismatch is a valid
/// [`Comparison`] with a populated [`Comparison::mismatch`].
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    #[error("first recording: {0}")]
    Left(#[source] io::Error),
    #[error("second recording: {0}")]
    Right(#[source] io::Error),
    #[error("one recording lacks $timescale")]
    MissingTimescale,
    #[error("recordings start at different times")]
    DifferentStarts,
    #[error("selected signal values exceed the {0}-byte expanded value budget")]
    SignalLimit(u64),
    #[error("comparison values exceed the {0}-byte expanded value budget")]
    ComparisonLimit(u64),
    /// The common prefix agrees, but one recording ends earlier.
    #[error("incomplete comparison after {} samples ({} vs {} {})", .0.samples, .0.left, .0.right, .0.unit)]
    Incomplete(Coverage),
    #[error("{0}")]
    Invalid(String),
}

impl<R: io::BufRead> VcdReader<R> {
    /// Compare settled samples in one pass, retaining a bounded window of
    /// selected changes. Both streams are validated through EOF before
    /// returning equality or a difference. X and Z are distinct.
    ///
    /// Unequal recording lengths can establish an earlier mismatch. Such a
    /// result has incomplete coverage. An equal prefix alone returns
    /// [`Error::Incomplete`]. An unknown clock is an input error.
    pub fn compare(
        self,
        other: VcdReader<impl io::BufRead>,
        options: &Options<'_>,
    ) -> Result<Comparison, Error> {
        engine::run(self, other, options)
    }
}
