//! Shared setup for test plans and interactive reference simulations.

use crate::{SignalId, SimDesign};
use std::collections::BTreeMap;

/// Lookup index for one concrete design. Paths use the simulator's selected
/// top spelling and include any concrete generate indices or local qualifiers.
/// A lookup never grants drive access to the returned signal.
pub struct SignalPaths<'d> {
    names: BTreeMap<&'d str, Option<SignalId>>,
}

impl<'d> SignalPaths<'d> {
    /// Index full and top-relative source paths and physical top port names.
    pub fn new(design: &'d SimDesign) -> Self {
        let mut names = BTreeMap::new();
        let mut add = |name: &'d str, signal| {
            names
                .entry(name)
                .and_modify(|known| {
                    if *known != Some(signal) {
                        *known = None;
                    }
                })
                .or_insert(Some(signal));
        };
        for port in design.top_ports() {
            add(&port.name, port.signal);
        }
        let root = design.instances.first().map(|top| top.source.path.as_str());
        for (id, signal) in design.signals.iter().enumerate() {
            let path = &signal.source.path;
            add(path, SignalId(id));
            if let Some(root) = root
                && let Some(relative) = path.strip_prefix(root).and_then(|p| p.strip_prefix('.'))
            {
                add(relative, SignalId(id));
            }
        }
        Self { names }
    }

    /// Resolve an exact path or top port. Never guess by matching a suffix.
    pub fn resolve(&self, path: &str) -> Result<SignalId, String> {
        match self.names.get(path) {
            Some(Some(id)) => Ok(*id),
            Some(None) => Err(format!("ambiguous signal path {path:?}")),
            None => Err(format!("unknown signal path {path:?}")),
        }
    }
}

/// Check the test simulator storage budget and require a top without unbound
/// external models. Call before allocating a plan or interactive trajectory.
/// Other backends and simulations with explicit models have separate policies.
pub fn validate_test_design(design: &SimDesign) -> Result<(), String> {
    if design.instances.is_empty() {
        return Err("missing simulation top".into());
    }
    if let Some(external) = design.externs.first() {
        let path = &design.instances[external.instance.0].source.path;
        return Err(format!("unregistered extern cell {path}"));
    }
    let slots = design
        .memories
        .iter()
        .map(|m| u64::from(m.depth) * u64::from(m.width.div_ceil(64).max(2)))
        .chain(
            design
                .signals
                .iter()
                .map(|s| u64::from(s.width.div_ceil(64).max(2))),
        )
        .fold(0u64, u64::saturating_add);
    if slots > 8 * 1024 * 1024 {
        return Err("design exceeds test simulator storage budget".into());
    }
    Ok(())
}
