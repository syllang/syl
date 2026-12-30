//! Shared setup for test plans and interactive reference simulations.

use crate::{MemId, SignalId, SimDesign};
use std::collections::BTreeMap;

/// Lookup index for one concrete design. Paths use the simulator's selected
/// top spelling and include any concrete generate indices or local qualifiers.
/// A lookup never grants drive access to the returned signal.
pub struct SignalPaths<'d>(Paths<'d, SignalId>);

impl<'d> SignalPaths<'d> {
    /// Index full and top-relative source paths and physical top port names.
    pub fn new(design: &'d SimDesign) -> Self {
        let signals = design
            .signals
            .iter()
            .enumerate()
            .map(|(i, net)| (net.source.path.as_str(), SignalId(i)));
        let mut paths = Paths::new(design, signals);
        for port in design.top_ports() {
            add(&mut paths.exact, &port.name, port.signal);
        }
        Self(paths)
    }

    /// Resolve an exact path or top port. Never guess by matching a suffix.
    pub fn resolve(&self, path: &str) -> Result<SignalId, String> {
        self.0.resolve("signal", path)
    }
}

/// Read-only memory lookup in one concrete design, separate from net names.
pub struct MemoryPaths<'d>(Paths<'d, MemId>);

impl<'d> MemoryPaths<'d> {
    /// Index concrete memory paths including generated instance indices.
    pub fn new(design: &'d SimDesign) -> Self {
        let memories = design
            .memories
            .iter()
            .enumerate()
            .map(|(i, mem)| (mem.source.path.as_str(), MemId(i)));
        Self(Paths::new(design, memories))
    }

    /// Resolve a full or top-relative memory path without suffix matching.
    pub fn resolve(&self, path: &str) -> Result<MemId, String> {
        self.0.resolve("memory", path)
    }
}

struct Paths<'d, Id> {
    exact: Index<'d, Id>,
    relative: Index<'d, Id>,
    canonical: Option<String>,
}

type Index<'d, Id> = BTreeMap<&'d str, Option<Id>>;

fn add<'d, Id: Copy + Eq>(index: &mut Index<'d, Id>, name: &'d str, id: Id) {
    index
        .entry(name)
        .and_modify(|known| {
            if *known != Some(id) {
                *known = None;
            }
        })
        .or_insert(Some(id));
}

impl<'d, Id: Copy + Eq> Paths<'d, Id> {
    // A plan may select its top by short name even when the saved instance
    // used its canonical Syl path. Share one relative index for both roots.
    fn new(design: &'d SimDesign, paths: impl Iterator<Item = (&'d str, Id)>) -> Self {
        let mut exact = Index::new();
        let mut relative = Index::new();
        let top = design.instances.first();
        let canonical = top.and_then(|top| {
            let name = design.families.get(top.template.0)?.module.join(".");
            (!name.is_empty() && name != top.source.path).then_some(name)
        });
        for (path, id) in paths {
            add(&mut exact, path, id);
            if let Some(top) = top
                && let Some(local) = path
                    .strip_prefix(&top.source.path)
                    .and_then(|p| p.strip_prefix('.'))
            {
                add(&mut relative, local, id);
            }
        }
        Self {
            exact,
            relative,
            canonical,
        }
    }

    fn resolve(&self, kind: &str, path: &str) -> Result<Id, String> {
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
            None => Err(format!("unknown {kind} path {path:?}")),
            Some(Some(id)) if matches.all(|other| other == Some(id)) => Ok(id),
            _ => Err(format!("ambiguous {kind} path {path:?}")),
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
