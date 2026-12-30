//! On-demand inspection of elaborated Syl hardware.
//!
//! [`HardwareIndex`] specializes one top over a single immutable analysis
//! snapshot. It does not emit RTL or execute the design. [`Inspection`] is
//! the common serialized contract used by the CLI and IDE. Its ranges are
//! half-open, zero-based, and include both UTF-16 positions and byte offsets.

mod analysis;
mod build;
mod cursor;
mod focus;
mod graph;
mod location;
mod model;
mod pages;
mod paths;

pub use focus::{FOCUS_SCHEMA_VERSION, FocusedInspection};
pub use location::SourceLocation;
pub use model::{
    AssemblyBinding, BitRange, CombinationalPath, Crossing, CrossingEvidence, CrossingKind,
    Dependency, Direction, EdgeKind, Inspection, Instance, InstanceKind, Latency, LatencyReason,
    PathStop, Reset, ResetMode, ResetPolarity, Role, SCHEMA_VERSION, Signal, SignalKind,
};
pub use pages::{
    DependencyPage, DocumentPage, DocumentTarget, MAX_PAGE_SIZE, PageInfo, PageRequest,
};
pub use syl_elab::specialization::{Bindings, ParamValue, dimension};

use crate::{AnalysisSnapshot, CancellationToken, DocumentUri, ProjectError};
use cursor::CursorIndex;
use graph::Graph;
use std::collections::BTreeMap;
use syl_hw::{HwSelectionError, ParametricHwDesign};
use syl_span::SourcePosition;

/// A selected signal is an exact source path, optionally relative to the top.
/// Both path limits apply to a single request. Enumeration is deterministic.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InspectOptions {
    pub signal: Option<String>,
    /// Maximum number of edges per path, from 1 through 256.
    pub max_depth: usize,
    /// Maximum number of paths across both directions, from 1 through 1024.
    pub max_paths: usize,
}

impl Default for InspectOptions {
    fn default() -> Self {
        Self {
            signal: None,
            max_depth: 32,
            max_paths: 64,
        }
    }
}

/// Inspection errors preserve cancellation and ambiguous selections as
/// distinct outcomes so clients can suppress stale work or offer a picker.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum HardwareError {
    #[error("hardware inspection cancelled")]
    Cancelled,
    #[error("no valid hardware graph is available for this snapshot")]
    Unavailable,
    #[error("unknown top module `{name}`")]
    UnknownTop { name: String },
    #[error("ambiguous hardware top. Choose one of {}", candidates.join(", "))]
    AmbiguousTop { candidates: Vec<String> },
    #[error("invalid inspection cursor. Use the next cursor from the preceding page")]
    InvalidCursor,
    #[error("inspection cursor expired or belongs to a different query. Restart at the first page")]
    StaleCursor,
    #[error("focused inspection requires a signal")]
    MissingSignal,
    #[error("unknown signal `{name}`")]
    UnknownSignal { name: String },
    #[error("{name} must be in 1..={max}")]
    InvalidLimit { name: &'static str, max: usize },
    #[error("{0}")]
    InvalidDesign(String),
    #[error("hardware inspection exceeded the {0} limit")]
    LimitExceeded(&'static str),
}

type Result<T> = std::result::Result<T, HardwareError>;

impl From<HwSelectionError> for HardwareError {
    fn from(error: HwSelectionError) -> Self {
        match error {
            HwSelectionError::AmbiguousTop { paths, .. } => {
                Self::AmbiguousTop { candidates: paths }
            }
            HwSelectionError::UnknownTop { name } => Self::UnknownTop { name },
            other => Self::InvalidDesign(other.to_string()),
        }
    }
}

fn check(token: &CancellationToken) -> Result<()> {
    if token.is_cancelled() {
        Err(HardwareError::Cancelled)
    } else {
        Ok(())
    }
}

fn project_error(error: ProjectError) -> HardwareError {
    match error {
        ProjectError::Cancelled => HardwareError::Cancelled,
        other => HardwareError::InvalidDesign(other.to_string()),
    }
}

/// A reusable, protocol-neutral graph of one concrete hardware hierarchy.
/// No snapshot-local allocation IDs appear in its public results.
#[derive(Debug)]
pub struct HardwareIndex {
    top: String,
    hierarchy: BTreeMap<String, Instance>,
    graph: Graph,
    cursor: CursorIndex,
    page_snapshot: String,
    cdc_edges: Vec<Crossing>,
}

impl HardwareIndex {
    /// Inspect the workspace using the top's declared parameter defaults.
    pub fn build(
        snapshot: &AnalysisSnapshot,
        top: Option<&str>,
        token: &CancellationToken,
    ) -> Result<Self> {
        Self::with_parameters(snapshot, None, top, &Bindings::new(), token)
    }

    /// Inspect only the import closure of the requested document. A missing
    /// top selects a unique root declared in that document when possible.
    pub fn for_uri(
        snapshot: &AnalysisSnapshot,
        uri: &DocumentUri,
        top: Option<&str>,
        token: &CancellationToken,
    ) -> Result<Self> {
        Self::with_parameters(snapshot, Some(uri), top, &Bindings::new(), token)
    }

    /// Instantiate with explicit top-level parameters. Missing required values
    /// are errors. Unrelated packages are excluded when `uri` is present.
    pub fn with_parameters(
        snapshot: &AnalysisSnapshot,
        uri: Option<&DocumentUri>,
        top: Option<&str>,
        parameters: &Bindings,
        token: &CancellationToken,
    ) -> Result<Self> {
        let output = snapshot
            .hardware_output_with_token(uri, token)
            .map_err(project_error)?;
        check(token)?;
        let output = output.ok_or(HardwareError::Unavailable)?;
        let hw = output.hwir().ok_or(HardwareError::Unavailable)?;
        let metadata = output.metadata().ok_or(HardwareError::Unavailable)?;
        let top = match top {
            Some(name) => name.to_owned(),
            None => unique_root(hw, snapshot, uri)?,
        };
        let selection = hw.select_top(&top)?;
        let builder = build::Builder::new(hw, &selection, metadata, snapshot.source_map(), token)?;
        let (mut graph, hierarchy) = builder.specialize(&top, parameters)?;
        let cdc_edges = analysis::analyze(&mut graph, token)?;
        let cursor = CursorIndex::build(snapshot, &graph, token)?;
        let page_snapshot = pages::snapshot_id(snapshot, uri, &top, parameters, token)?;
        check(token)?;
        Ok(Self {
            top,
            hierarchy,
            graph,
            cursor,
            page_snapshot,
            cdc_edges,
        })
    }

    /// Return source IDs for all concrete signals at a cursor, including every
    /// specialization of a shared declaration. Positions are zero-based UTF-16.
    pub fn signals_at(&self, uri: &DocumentUri, position: SourcePosition) -> Vec<&str> {
        self.cursor.signals_at(uri, position, &self.graph)
    }

    fn selection(
        &self,
        options: &InspectOptions,
        token: &CancellationToken,
    ) -> Result<Option<usize>> {
        check(token)?;
        for (name, value, max) in [
            ("max_depth", options.max_depth, 256),
            ("max_paths", options.max_paths, 1024),
        ] {
            if !(1..=max).contains(&value) {
                return Err(HardwareError::InvalidLimit { name, max });
            }
        }
        options
            .signal
            .as_deref()
            .map(|name| {
                self.graph
                    .ids
                    .get(name)
                    .or_else(|| self.graph.ids.get(&format!("{}.{name}", self.top)))
                    .copied()
                    .ok_or_else(|| HardwareError::UnknownSignal {
                        name: name.to_owned(),
                    })
            })
            .transpose()
    }

    /// Query the full hierarchy, or direct neighbours and bounded combinational
    /// paths of a particular signal. Clock and reset edges remain distinguishable
    /// from data drivers.
    pub fn inspect(
        &self,
        options: &InspectOptions,
        token: &CancellationToken,
    ) -> Result<Inspection> {
        let selected = self.selection(options, token)?;
        let mut signals = Vec::new();
        let (paths, truncated) = if let Some(id) = selected {
            signals.push(self.graph.describe(id, token)?);
            paths::enumerate(&self.graph, id, options, token)?
        } else {
            for &id in self.graph.ids.values() {
                signals.push(self.graph.describe(id, token)?);
            }
            (Vec::new(), false)
        };
        let result = Inspection {
            schema_version: SCHEMA_VERSION,
            top: self.top.clone(),
            selected: selected.map(|id| self.graph.name(id).to_owned()),
            hierarchy: self.hierarchy.values().cloned().collect(),
            signals,
            cdc_edges: self.cdc_edges.clone(),
            paths,
            truncated,
        };
        check(token)?;
        Ok(result)
    }
}

fn unique_root(
    hw: &ParametricHwDesign,
    snapshot: &AnalysisSnapshot,
    uri: Option<&DocumentUri>,
) -> Result<String> {
    let mut modules = hw.root_modules()?;
    if let Some(file) = uri.and_then(|uri| snapshot.file_by_uri(uri)) {
        let local = modules
            .iter()
            .copied()
            .filter(|module| {
                module
                    .origin()
                    .is_some_and(|origin| origin.source() == file.source_id())
            })
            .collect::<Vec<_>>();
        if !local.is_empty() {
            modules = local;
        }
    }
    match modules.as_slice() {
        [] => Err(HardwareError::Unavailable),
        [module] => Ok(module.name().to_owned()),
        _ => {
            let mut candidates = modules
                .iter()
                .map(|module| {
                    if module.canonical_path().is_empty() {
                        module.name().to_owned()
                    } else {
                        module.canonical_path().join(".")
                    }
                })
                .collect::<Vec<_>>();
            candidates.sort();
            Err(HardwareError::AmbiguousTop { candidates })
        }
    }
}

#[cfg(test)]
mod tests;
