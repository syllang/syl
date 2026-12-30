//! Resolve dotted names by matching compiler descriptions, never by
//! transforming names. Metadata queries are recorded just like user reads.
use super::{Direction, Session, Signal, Step};
use crate::Result;
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Default)]
pub(super) struct Inputs {
    descriptions: Option<Vec<(String, Signal)>>,
    aliases: BTreeMap<String, String>,
}

impl Session {
    pub(super) fn prepare(&mut self, step: Step) -> Result<Value> {
        step.request(|name| self.resolve_input(name))
    }

    fn resolve_input(&mut self, name: &str) -> Result<Option<String>> {
        if let Some(pin) = self.inputs.aliases.get(name) {
            return Ok(Some(pin.clone()));
        }
        if self.ports.iter().any(|port| port.name == name) {
            return Ok(None);
        }
        let target = self.describe(name)?;
        if target.kind.as_deref() != Some("port") {
            return Ok(None);
        }
        if self.inputs.descriptions.is_none() {
            let pins = self
                .ports
                .iter()
                .filter(|pin| !pin.clock && pin.direction != Direction::Out)
                .map(|pin| pin.name.clone())
                .collect::<Vec<_>>();
            let mut descriptions = Vec::with_capacity(pins.len());
            for batch in pins.chunks(128) {
                let signals = self.describe_many(batch)?;
                descriptions.extend(batch.iter().cloned().zip(signals));
            }
            self.inputs.descriptions = Some(descriptions);
        }
        let mut matches = self
            .inputs
            .descriptions
            .iter()
            .flatten()
            .filter(|(_, signal)| *signal == target);
        let (Some((pin, _)), None) = (matches.next(), matches.next()) else {
            // Preserve the original name for the simulator's validation
            // diagnostic when it is not exactly one drivable port.
            return Ok(None);
        };
        self.inputs.aliases.insert(name.into(), pin.clone());
        Ok(Some(pin.clone()))
    }
}
