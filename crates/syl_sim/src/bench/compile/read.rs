//! A read can refer to any concrete signal. Only physical ports can be
//! scheduled or driven, and only physical outputs can enter a replay.
use super::{Binder, HwDirection, PlanError, Port, Result, SignalId, SimDesign, schema};
use crate::live::SignalPaths;
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy)]
pub(in crate::bench) struct ReadSignal<'d> {
    pub name: &'d str,
    pub id: SignalId,
    pub width: u32,
    top: Option<Port<'d>>,
}

impl<'d> ReadSignal<'d> {
    pub(in crate::bench) fn is_input(self) -> bool {
        self.top.is_some_and(|p| p.direction == HwDirection::In)
    }

    pub(in crate::bench) fn output(self) -> Option<Port<'d>> {
        self.top.filter(|p| p.direction != HwDirection::In)
    }

    pub(super) fn capture_cost(self) -> u64 {
        self.output().map_or(0, Port::capture_cost)
    }
}

impl<'d> Binder<'d> {
    pub(super) fn bind_observations(
        &mut self,
        doc: &schema::Document,
        design: &'d SimDesign,
    ) -> Result<()> {
        if doc.observe.is_empty() {
            return Ok(());
        }
        let paths = SignalPaths::new(design);
        let ports: BTreeMap<_, _> = self.ports.values().map(|&p| (p.id, p)).collect();
        let mut cost = 0;
        for (alias, path) in &doc.observe {
            let field = format!("observe.{alias}");
            let mut bytes = alias.bytes();
            if !bytes
                .next()
                .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
                || !bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
            {
                return Err(PlanError::new(field, "expected an ASCII identifier"));
            }
            let id = paths.resolve(path).map_err(|e| PlanError::new(&field, e))?;
            let signal = design.signal(id);
            let name = signal.source.path.as_str();
            let width = signal.width;
            // Each requested alias owns one final exact-width sample in the
            // report, even if it is never used in a check.
            cost += 640 + alias.len() as u64 + name.len() as u64 + u64::from(width);
            if width > 1024 * 1024 || cost > 64 * 1024 * 1024 {
                return Err(PlanError::new(
                    field,
                    "observations exceed value storage budget",
                ));
            }
            self.observations.insert(
                alias.clone(),
                ReadSignal {
                    name,
                    id,
                    width,
                    top: ports.get(&id).copied(),
                },
            );
        }
        Ok(())
    }

    pub(super) fn read(&self, path: &str, name: &str) -> Result<ReadSignal<'d>> {
        if let Some(alias) = name.strip_prefix('@') {
            return self
                .observations
                .get(alias)
                .copied()
                .ok_or_else(|| PlanError::new(path, format!("unknown observation {name:?}")));
        }
        let port = self.port(path, name)?;
        Ok(ReadSignal {
            name: port.name,
            id: port.id,
            width: port.width,
            top: Some(port),
        })
    }
}
