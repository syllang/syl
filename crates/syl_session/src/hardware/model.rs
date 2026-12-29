use super::SourceLocation;
use serde::Serialize;
use std::collections::BTreeMap;
use syl_elab::specialization::{Bindings, ParamValue};

/// Version of the serialized inspection contract shared by CLI and IDE clients.
pub const SCHEMA_VERSION: u32 = 1;

/// Result of specializing a design and optionally tracing one signal.
///
/// IDs are case-sensitive Syl hierarchy paths rooted at `top`. The hierarchy
/// and crossing list cover this entire specialization. A selected query returns
/// only that signal in `signals` and includes bounded paths in both directions.
/// No path enumeration occurs when `selected` is absent. A returned field
/// keeps its caller-visible path. A shadowed local gains a `$local` scope,
/// e.g. `Top.buffered.$local.valid` for the register behind `Top.buffered.valid`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct Inspection {
    pub schema_version: u32,
    pub top: String,
    pub selected: Option<String>,
    pub hierarchy: Vec<Instance>,
    pub signals: Vec<Signal>,
    pub cdc_edges: Vec<Crossing>,
    pub paths: Vec<CombinationalPath>,
    /// True when the depth, count or traversal work limit stopped enumeration.
    pub truncated: bool,
}

/// Specializations carry the evaluated bindings of a placed module. In-place
/// expansions may have no preserved bindings or independent definition.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct Instance {
    pub id: String,
    pub parent: Option<String>,
    pub kind: InstanceKind,
    pub module: String,
    pub canonical_path: Option<String>,
    /// Natural numbers serialize as decimal strings, preserving all 64 bits.
    /// Boolean parameters serialize as JSON booleans.
    #[serde(serialize_with = "serialize_parameters")]
    pub parameters: Bindings,
    /// Call site, or the definition for the root.
    pub source: Option<SourceLocation>,
    pub definition: Option<SourceLocation>,
}

fn serialize_parameters<S: serde::Serializer>(
    values: &Bindings,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    #[derive(Serialize)]
    #[serde(untagged)]
    enum Value {
        Natural(String),
        Bool(bool),
    }
    values
        .iter()
        .map(|(key, value)| {
            (
                key,
                match value {
                    ParamValue::Nat(value) => Value::Natural(value.to_string()),
                    ParamValue::Bool(value) => Value::Bool(*value),
                },
            )
        })
        .collect::<BTreeMap<_, _>>()
        .serialize(serializer)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum InstanceKind {
    Module,
    Inline,
    Extern,
}

/// An inspectable hardware object. A memory's width is the width of one word.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct Signal {
    pub id: String,
    pub instance: String,
    pub name: String,
    pub physical_name: String,
    pub kind: SignalKind,
    pub width: u32,
    pub depth: Option<u32>,
    pub source: Option<SourceLocation>,
    /// Set on clock ports and named clock nets.
    pub is_clock: bool,
    /// Declared domain parameter on a clock or reset, if present.
    pub domain: Option<String>,
    /// Canonical launch clocks, propagated through combinational connections.
    pub clocks: Vec<String>,
    /// True when a data input or opaque driver can also reach this signal.
    pub unknown_clock: bool,
    /// Reset configuration on a reset net or on the register using that reset.
    pub reset: Option<Reset>,
    pub latency: Latency,
    pub drivers: Vec<Dependency>,
    pub consumers: Vec<Dependency>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum SignalKind {
    Input,
    Output,
    Inout,
    Wire,
    Register,
    Memory,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct Reset {
    pub signal: String,
    pub mode: ResetMode,
    pub polarity: ResetPolarity,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ResetMode {
    Sync,
    Async,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ResetPolarity {
    ActiveHigh,
    ActiveLow,
}

/// Structural delay from a top-level data input in register boundaries.
/// A cycle count is reported only when every contributing data path agrees.
/// It makes no promise about a protocol transfer or physical timing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct Latency {
    pub cycles: Option<u32>,
    pub reason: Option<LatencyReason>,
}

impl Latency {
    pub(super) fn unknown(reason: LatencyReason) -> Self {
        Self {
            cycles: None,
            reason: Some(reason),
        }
    }

    pub(super) fn fixed(cycles: u32) -> Self {
        Self {
            cycles: Some(cycles),
            reason: None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum LatencyReason {
    ClockCrossing,
    Feedback,
    Memory,
    Opaque,
    Bidirectional,
    DynamicSelection,
    Undriven,
    MixedDepth,
    Constant,
    Control,
}

/// A direct drive or read. `bits` selects the queried signal. `related_bits`
/// selects the other endpoint. A constant drive has no source signal. Logs
/// and assertions consume data without producing another hardware signal.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct Dependency {
    pub signal: Option<String>,
    pub kind: EdgeKind,
    pub role: Role,
    pub bits: BitRange,
    pub related_bits: Option<BitRange>,
    /// Origin of the assignment, instance connection, or observation.
    pub source: Option<SourceLocation>,
    /// Source instance paths in the expansion stack at this site.
    pub expansions: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum EdgeKind {
    Continuous,
    Connection,
    Register,
    MemoryInit,
    MemoryWrite,
    MemoryRead,
    Inout,
    Assertion,
    Log,
    Extern,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Role {
    Data,
    Condition,
    Address,
    Enable,
    Mask,
    Clock,
    Reset,
    ResetValue,
    Message,
}

/// Zero-based inclusive packed bit interval. For a runtime selector the
/// interval is a conservative enclosing range and `dynamic` is true.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[non_exhaustive]
pub struct BitRange {
    pub low: u32,
    pub high: u32,
    pub dynamic: bool,
}

/// A declared CDC channel or a sampling edge between different launch clocks.
/// An absent source clock indicates an uncharacterized launch, such as a pin.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct Crossing {
    pub from: String,
    pub to: String,
    pub source_clock: Option<String>,
    pub destination_clock: String,
    pub kind: CrossingKind,
    pub evidence: CrossingEvidence,
    pub source: Option<SourceLocation>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum CrossingKind {
    TwoFlopSync,
    Handshake,
    AsyncFifo,
    Custom,
    Sample,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum CrossingEvidence {
    CheckedSource,
    TrustedExtern,
    Connection,
}

/// Paths start at the requested signal. Locations and bit intervals line up
/// one-to-one with the signal IDs. A sequential endpoint is a traversal cut.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct CombinationalPath {
    pub direction: Direction,
    pub signals: Vec<String>,
    pub locations: Vec<Option<SourceLocation>>,
    pub bits: Vec<BitRange>,
    pub stop: PathStop,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Direction {
    Upstream,
    Downstream,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum PathStop {
    Input,
    Output,
    Constant,
    Sequential,
    Memory,
    Opaque,
    Bidirectional,
    Cycle,
    DepthLimit,
    Undriven,
    Unused,
    Observation,
}
