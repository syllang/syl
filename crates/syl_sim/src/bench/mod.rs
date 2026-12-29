//! Bounded, deterministic, four-state test plans for concrete Syl designs.
//!
//! A tick applies drives together, settles, samples handshakes, pulses all
//! due clocks as a group, then evaluates waits and output expectations.
//! Clocks pulse at `phase + n * period` starting at tick zero. A configured
//! reset asserts for its first `ticks` ticks according to the port polarity.
//! All timeouts use ticks, including ticks on which no clock fires.
//! A scheduled synchronous reset must reach each associated clock. A
//! handshake or clocked scoreboard cannot transfer while its domain resets.
//! Explicit expectations and monitors can still check reset behavior.
//!
//! A plan names one `top`, optional `params` and `seed`, and a nonempty list
//! of `steps`. All non-clock inputs need a driver at tick zero. Use unsigned
//! integers that fit, booleans for one bit, or exact-width 01xz strings.
//! Each step applies `drive` once and draws `random` values from inclusive
//! `min` and `max` bounds on every tick (`hold: true` draws once per repeat).
//! Choose a fixed `ticks` duration (default one), `wait` for an `until` map,
//! or `handshake` on one `clock` with one-bit `valid` and `ready`. Both
//! variable-duration forms require a positive `timeout`. Each `repeat`
//! iteration checks `expect` on completion. At most a million ticks can be
//! scheduled, counting the entire timeout for every iteration.
//!
//! Declare read-only aliases with `"observe":{"first":"buffered.head"}`.
//! Use `@first` in expectations, wait conditions, guards and scoreboards.
//! A path must identify an exact signal in this specialization. An alias
//! never grants write access or changes the direction of a top port.
//! All run methods check aliases. Use [`TestBench::run_observed`] to retain
//! their four-state values at completion or the first failure.
//!
//! Monitors, ordered scoreboards and coverage bins with a `clock` sample
//! before that clock's rising edge. Without a clock they sample settled
//! outputs after every tick. Use a `when` map for an exact conjunction, e.g.
//! `{"rst":false,"valid":true,"ready":true}`. A monitor must trigger, a
//! scoreboard must drain exactly, and bins require one hit by default.
//!
//! [`TestPlan::parse`] accepts schema version 1 JSON. Resolve its top with
//! [`TestPlan::design`] or supply an already specialized design to
//! [`TestPlan::compile`]. A compiled [`TestBench`] can be run repeatedly
//! with independent simulator state and seed overrides.
mod compile;
mod replay;
mod run;
mod schema;

use crate::{ParamValue, SimDesign, SimError};
use serde::Serialize;
use std::collections::BTreeMap;
use syl_span::Span;

/// Maximum size of a single plan, including whitespace, in bytes.
pub const MAX_PLAN_BYTES: usize = 4 * 1024 * 1024;
const MAX_TICKS: u64 = 1_000_000;

/// Invalid schema, port binding or execution budget. No test verdict is
/// produced for an invalid plan.
#[derive(Debug, thiserror::Error, Serialize)]
#[error("{field}: {message}")]
pub struct PlanError {
    pub field: String,
    pub message: String,
}

impl PlanError {
    fn new(field: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            field: field.into(),
            message: message.into(),
        }
    }
}

/// A parsed plan. Shape errors are diagnosed before hardware specialization.
#[derive(Debug)]
pub struct TestPlan(schema::Document);

impl TestPlan {
    /// The module selector exactly as written in the plan. Callers can
    /// validate top-specific inputs before reading any declared images.
    pub fn top(&self) -> &str {
        &self.0.top
    }

    /// Reject unknown fields, duplicate names, positional records and
    /// unsupported schema versions. Semantic checks occur in `compile`.
    pub fn parse(bytes: &[u8]) -> Result<Self, PlanError> {
        if bytes.len() > MAX_PLAN_BYTES {
            return Err(PlanError::new(
                "$",
                format!("plan exceeds {MAX_PLAN_BYTES} bytes"),
            ));
        }
        let schema::Object(doc) = serde_json::from_slice::<schema::Object<schema::Document>>(bytes)
            .map_err(|e| PlanError::new("$", e.to_string()))?;
        if doc.schema_version != 1 {
            return Err(PlanError::new(
                "schema_version",
                format!("expected 1, got {}", doc.schema_version),
            ));
        }
        if doc.top.trim().is_empty() {
            return Err(PlanError::new("top", "expected a cell name"));
        }
        if doc.steps.is_empty() {
            return Err(PlanError::new("steps", "expected at least one step"));
        }
        if doc.steps.len() > 65_536 {
            return Err(PlanError::new(
                "steps",
                "more than 65536 steps, use repeat or ticks",
            ));
        }
        Ok(Self(doc))
    }

    /// Explicit parameter choices. Keep these distinct from the evaluated
    /// defaults in the test report when recording a portable instance.
    pub fn parameters(&self) -> &BTreeMap<String, ParamValue> {
        &self.0.params
    }

    /// Alias declarations as written, before resolving concrete paths.
    pub fn observations(&self) -> &BTreeMap<String, String> {
        &self.0.observe
    }

    /// Specialize exactly one matching module. A short name is only valid
    /// when it identifies a unique module in the project.
    pub fn design(&self, hw: &syl_hw::ParametricHwDesign) -> Result<SimDesign, SimError> {
        SimDesign::from_hwir(hw, &self.0.top, &self.0.params)
    }

    /// Use the plan's top and parameters with the caller's memory image reader.
    pub fn design_with_images(
        &self,
        hw: &syl_hw::ParametricHwDesign,
        load: impl FnMut(&str) -> Result<std::sync::Arc<str>, String>,
    ) -> Result<SimDesign, crate::SimLoadError> {
        SimDesign::from_hwir_with_images(hw, &self.0.top, &self.0.params, load)
    }

    /// Bind names, widths, ownership and execution limits for every step,
    /// including steps after a potentially failing assertion.
    pub fn compile<'d>(&self, design: &'d SimDesign) -> Result<TestBench<'d>, PlanError> {
        compile::bind(&self.0, design)
    }
}

/// A fully validated program. All ports and clocks are bound to dense IDs.
#[derive(Debug)]
pub struct TestBench<'d> {
    design: &'d SimDesign,
    seed: u64,
    clocks: Vec<compile::Clock<'d>>,
    resets: Vec<compile::Reset<'d>>,
    steps: Vec<compile::Step<'d>>,
    observations: BTreeMap<String, compile::ReadSignal<'d>>,
    observers: Vec<compile::Observer<'d>>,
    capture_cost: u64,
}

/// Capturing an explicit replay is optional so long runs use bounded memory.
#[derive(Clone, Copy, Debug, Default)]
pub struct RunOptions {
    /// Override the plan's deterministic seed for this run only.
    pub seed: Option<u64>,
    /// Record the concrete prefix through the first failure.
    pub capture: bool,
    /// Capture and try bounded deletion of irrelevant steps on a concrete
    /// assertion or output mismatch. The original verdict is retained.
    pub minimize: bool,
}

/// A portable `sylc sim --stimulus` step. Vectors are exact-width,
/// most-significant-bit-first strings over 0, 1, x and z.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize)]
pub struct StimulusStep {
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub drive: BTreeMap<String, String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub clocks: Vec<String>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub expect: BTreeMap<String, String>,
}

/// First observation that stopped a concrete replay. The zero-based step
/// indexes the exported sequence, which may split one tick around a pulse.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReplayFailure {
    Assertion {
        step: usize,
        phase: &'static str,
        failure: crate::AssertionFailure,
    },
    Mismatch {
        step: usize,
        cycle: u64,
        path: String,
        span: Span,
        expected: String,
        observed: String,
    },
    /// An unknown assertion, overlapping unique selector or evaluation error.
    Runtime {
        step: usize,
        phase: &'static str,
        cycle: u64,
        message: String,
    },
}

/// Check an entire captured sequence, then play it on fresh four-state
/// simulator state. Stop at the first failure, sampling any requested VCD
/// through the failing event. A clean prefix says nothing about observers
/// or timeouts that require the original test plan.
pub fn replay_stimulus(
    design: &SimDesign,
    steps: &[StimulusStep],
    vcd: Option<&mut dyn std::io::Write>,
) -> Result<Option<ReplayFailure>, PlanError> {
    replay::captured(design, steps, vcd)
}

/// Step, iteration and tick are zero-based. `phase` distinguishes a pre-edge sample from
/// the output after a pulse. A failing edge does not commit storage updates.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TestFailure {
    pub code: &'static str,
    pub step: usize,
    pub iteration: u64,
    pub tick: u64,
    /// One-based attempted edge for hardware assertions, otherwise the
    /// committed rising-group count at the observation.
    pub cycle: u64,
    pub phase: &'static str,
    pub message: String,
    pub path: Option<String>,
    pub observer: Option<String>,
    /// Zero-based index of the failing scoreboard transaction.
    pub transaction: Option<usize>,
    pub expected: Option<String>,
    pub observed: Option<String>,
    /// Source span in the design's compilation database, when available.
    #[serde(skip)]
    pub span: Option<Span>,
}

/// An extra or incorrect value counts as observed, but cannot match.
#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct ScoreboardReport {
    pub expected: usize,
    pub observed: usize,
    pub matched: usize,
}

/// Most recent state at the end of the run or at its first failure.
/// The zero-based tick and phase refer to the original test run.
#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Observation {
    pub path: String,
    pub width: u32,
    pub value: String,
    pub tick: u64,
    /// Number of committed rising groups. A failed edge is not counted.
    pub cycle: u64,
    pub phase: &'static str,
}

/// A bin with zero required hits is informational.
#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct CoverageReport {
    pub hits: u64,
    pub min_hits: u64,
}

/// The concrete replay runs independently on a fresh simulator. A
/// `plan_only` failure needs the original plan for its verdict. Other
/// kinds (`pass`, `mismatch`, `assertion`) describe the verified trace.
#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct ReplayReport {
    pub kind: &'static str,
    /// Concrete failing cycle after any reduction, absent on pass or a
    /// plan-only failure. Uses the same convention as `TestFailure::cycle`.
    pub cycle: Option<u64>,
    pub original_steps: usize,
    pub steps: usize,
    pub attempts: usize,
    pub budget_exhausted: bool,
}

/// Deterministic JSON report. The potentially large replay is exported
/// separately. `ticks` counts attempted ticks and `cycles` committed groups
/// with at least one rising edge, including generated-clock activity.
#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct TestReport {
    pub schema_version: u32,
    pub top: String,
    #[serde(serialize_with = "schema::serialize_parameters")]
    pub params: BTreeMap<String, ParamValue>,
    pub seed: u64,
    pub status: &'static str,
    pub ticks: u64,
    pub cycles: u64,
    pub checks: u64,
    pub assertions: u64,
    /// Number of enabled samples of each named monitor.
    pub monitors: BTreeMap<String, u64>,
    pub scoreboards: BTreeMap<String, ScoreboardReport>,
    pub coverage: BTreeMap<String, CoverageReport>,
    pub logs: Vec<String>,
    pub omitted_logs: u64,
    pub failure: Option<Box<TestFailure>>,
    pub replay: Option<ReplayReport>,
    #[serde(skip)]
    pub stimulus: Vec<StimulusStep>,
}

/// The ordinary test report and one snapshot per requested alias.
/// JSON keeps the fields of [`TestReport`] at the top level and omits
/// `observations` when the plan declares no aliases.
#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct ObservedReport {
    #[serde(flatten)]
    pub report: TestReport,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub observations: BTreeMap<String, Observation>,
}
