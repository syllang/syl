//! Preserve the shortest path through each particular instance. A flop
//! advances the count only if its clock resolves to the requested port.
use super::super::{aliases_for, flatten};
use super::{Graph, canonical_clock, place_root};
use crate::eir::{EirDesign, EirDirection, EirInstance, EirItem, EirPortDomain};
use std::collections::{BTreeMap, BTreeSet};

pub(super) struct Frame<'a> {
    pub prefix: &'a str,
    pub aliases: &'a BTreeMap<String, String>,
    pub clocks: &'a BTreeSet<String>,
}
impl Graph {
    pub(super) fn expand(
        &mut self,
        design: &EirDesign,
        instance: &EirInstance,
        frame: Frame<'_>,
        stack: &mut BTreeSet<String>,
    ) {
        let Frame {
            prefix: parent,
            aliases,
            clocks,
        } = frame;
        let Some(child) = design
            .modules()
            .iter()
            .find(|m| m.name() == instance.module())
        else {
            return;
        };
        if !stack.insert(child.name().into()) {
            return;
        }
        let prefix = format!("{parent}{}.", instance.name());
        let mut local_clocks = BTreeSet::new();
        let mut inputs = Vec::new();
        let mut outputs = Vec::new();
        for connection in instance.connections() {
            let Some(port) = child
                .ports()
                .iter()
                .find(|p| p.name() == connection.formal())
            else {
                continue;
            };
            let actual = connection.actual();
            if matches!(port.domain(), EirPortDomain::Clock { .. }) {
                if clocks.contains(&canonical_clock(&actual.fact_key(), aliases)) {
                    local_clocks.insert(port.name().to_owned());
                }
                continue;
            }
            let name = format!("{prefix}{}", port.name());
            if port.direction() != EirDirection::Out {
                self.read(parent, actual, &name, 0);
                inputs.push(name.clone());
            }
            if port.direction() != EirDirection::In
                && let Some(root) = place_root(actual)
            {
                self.connect(name.clone(), &format!("{parent}{root}"), 0);
                outputs.push(name);
            }
        }
        // Opaque instances provide no evidence of a destination-clock flop.
        if child.is_extern() {
            for input in inputs {
                for output in &outputs {
                    self.connect(input.clone(), output, 0);
                }
            }
        }
        let mut items = Vec::new();
        flatten(child.items(), &mut items);
        let local_aliases = aliases_for(&items);
        for item in items {
            match item {
                EirItem::Instance(i) => self.expand(
                    design,
                    i,
                    Frame {
                        prefix: &prefix,
                        aliases: &local_aliases,
                        clocks: &local_clocks,
                    },
                    stack,
                ),
                EirItem::Drive { lhs, rhs, .. } => {
                    if let Some(root) = place_root(&lhs.to_expr()) {
                        self.read(&prefix, rhs, &format!("{prefix}{root}"), 0);
                    }
                }
                EirItem::ClockedStorage {
                    clock,
                    target,
                    next,
                    reset,
                    ..
                } => {
                    let Some(root) = place_root(&target.to_expr()).map(str::to_owned) else {
                        continue;
                    };
                    let dest =
                        local_clocks.contains(&canonical_clock(&clock.fact_key(), &local_aliases));
                    let name = format!("{prefix}{root}");
                    self.read(&prefix, next, &name, usize::from(dest));
                    if let Some(reset) = reset {
                        self.read(&prefix, reset.condition(), &name, 0);
                        self.read(&prefix, reset.value(), &name, 0);
                    }
                }
                EirItem::MemoryWrite {
                    memory,
                    enable,
                    addr,
                    data,
                    mask,
                    ..
                } => {
                    for source in [enable, addr, data]
                        .into_iter()
                        .chain(mask.iter().map(|(bits, ..)| bits))
                    {
                        self.read(&prefix, source, &format!("{prefix}{memory}"), 0);
                    }
                }
                EirItem::MemorySyncRead {
                    target,
                    memory,
                    addr,
                    enable,
                    ..
                } => {
                    if let Some(root) = place_root(&target.to_expr()) {
                        let name = format!("{prefix}{root}");
                        self.connect(format!("{prefix}{memory}"), &name, 0);
                        self.read(&prefix, addr, &name, 0);
                        self.read(&prefix, enable, &name, 0);
                    }
                }
                _ => {}
            }
        }
        stack.remove(child.name());
    }
}
