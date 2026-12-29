//! A bounded context for a particular signal. Follow instance identities,
//! including inlined cells, instead of parsing the signal's dotted spelling.
use super::{
    CombinationalPath, Crossing, HardwareError, HardwareIndex, InspectOptions, Instance, Result,
    Signal, check, paths,
};
use crate::CancellationToken;
use serde::Serialize;

/// Opt-in signal inspection schema. Full inspections retain version 1.
pub const FOCUS_SCHEMA_VERSION: u32 = 2;

/// A signal with its direct dependencies and bounded combinational paths.
///
/// `hierarchy` runs from the root through the declaring instance. `cdc_edges`
/// contains crossings involving the selected endpoint or clock. Compare each
/// list length with its specialization-wide total to detect omitted context.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct FocusedInspection {
    pub schema_version: u32,
    pub top: String,
    pub selected: String,
    pub signals: [Signal; 1],
    pub paths: Vec<CombinationalPath>,
    /// Only path enumeration uses this flag.
    pub truncated: bool,
    pub hierarchy: Vec<Instance>,
    pub hierarchy_total: usize,
    pub cdc_edges: Vec<Crossing>,
    pub cdc_edges_total: usize,
}

impl HardwareIndex {
    /// Inspect one signal without materializing sibling instances or unrelated
    /// crossings. `options.signal` is required, with the same path syntax and
    /// traversal limits as [`Self::inspect`].
    pub fn inspect_focused(
        &self,
        options: &InspectOptions,
        token: &CancellationToken,
    ) -> Result<FocusedInspection> {
        let id = self
            .selection(options, token)?
            .ok_or(HardwareError::MissingSignal)?;
        let signal = self.graph.describe(id, token)?;
        let (paths, truncated) = paths::enumerate(&self.graph, id, options, token)?;
        let mut hierarchy = Vec::new();
        let mut parent = Some(signal.instance.as_str());
        while let Some(key) = parent {
            check(token)?;
            let instance = self.hierarchy.get(key).ok_or(HardwareError::Unavailable)?;
            parent = instance.parent.as_deref();
            hierarchy.push(instance.clone());
        }
        hierarchy.reverse();

        let selected = signal.id.clone();
        let mut cdc_edges = Vec::new();
        for crossing in &self.cdc_edges {
            check(token)?;
            if crossing.from == selected
                || crossing.to == selected
                || crossing.source_clock.as_ref() == Some(&selected)
                || crossing.destination_clock == selected
            {
                cdc_edges.push(crossing.clone());
            }
        }
        check(token)?;
        Ok(FocusedInspection {
            schema_version: FOCUS_SCHEMA_VERSION,
            top: self.top.clone(),
            selected,
            signals: [signal],
            paths,
            truncated,
            hierarchy,
            hierarchy_total: self.hierarchy.len(),
            cdc_edges,
            cdc_edges_total: self.cdc_edges.len(),
        })
    }
}
