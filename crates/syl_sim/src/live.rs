//! Shared setup for test plans and interactive reference simulations.

use crate::{SignalId, SimDesign};
use std::collections::BTreeMap;

/// Lookup index for one concrete design. Paths use the simulator's selected
/// top spelling and include any concrete generate indices or local qualifiers.
/// A lookup never grants drive access to the returned signal.
pub struct SignalPaths<'d> {
    exact: Index<'d>,
    relative: Index<'d>,
    canonical: Option<String>,
}

type Index<'d> = BTreeMap<&'d str, Option<SignalId>>;

fn add<'d>(index: &mut Index<'d>, name: &'d str, signal: SignalId) {
    index
        .entry(name)
        .and_modify(|known| {
            if *known != Some(signal) {
                *known = None;
            }
        })
        .or_insert(Some(signal));
}

impl<'d> SignalPaths<'d> {
    /// Index full and top-relative source paths and physical top port names.
    /// A plan may select its top by short name even when the saved instance
    /// used its canonical Syl path. Share one relative index for both roots.
    pub fn new(design: &'d SimDesign) -> Self {
        let mut exact = Index::new();
        let mut relative = Index::new();
        for port in design.top_ports() {
            add(&mut exact, &port.name, port.signal);
        }
        let top = design.instances.first();
        let canonical = top.and_then(|top| {
            let name = design.families.get(top.template.0)?.module.join(".");
            (!name.is_empty() && name != top.source.path).then_some(name)
        });
        for (id, signal) in design.signals.iter().enumerate() {
            let path = &signal.source.path;
            add(&mut exact, path, SignalId(id));
            if let Some(top) = top
                && let Some(local) = path
                    .strip_prefix(&top.source.path)
                    .and_then(|p| p.strip_prefix('.'))
            {
                add(&mut relative, local, SignalId(id));
            }
        }
        Self {
            exact,
            relative,
            canonical,
        }
    }

    /// Resolve an exact path or top port. Never guess by matching a suffix.
    pub fn resolve(&self, path: &str) -> Result<SignalId, String> {
        let canonical = self
            .canonical
            .as_ref()
            .and_then(|root| path.strip_prefix(root))
            .and_then(|p| p.strip_prefix('.'))
            .and_then(|local| self.relative.get(local));
        let mut matches = [self.exact.get(path), self.relative.get(path), canonical]
            .into_iter()
            .flatten()
            .copied();
        match matches.next() {
            None => Err(format!("unknown signal path {path:?}")),
            Some(Some(id)) if matches.all(|other| other == Some(id)) => Ok(id),
            _ => Err(format!("ambiguous signal path {path:?}")),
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
