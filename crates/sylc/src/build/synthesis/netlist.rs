//! Read only the fields needed for synthesis evidence. Never count library definitions as logic.
use super::{ConcreteTop, Memory, ParameterValue, Result, error};
use crate::build::interface::{Direction, Interface};
use serde::Deserialize;
use std::collections::BTreeMap;
use syl_session::instance::InstanceMode;

#[derive(Deserialize)]
pub(super) struct Netlist {
    pub creator: String,
    modules: BTreeMap<String, Module>,
}

#[derive(Deserialize)]
pub(super) struct Module {
    cells: BTreeMap<String, Cell>,
    ports: BTreeMap<String, Port>,
    #[serde(default)]
    attributes: BTreeMap<String, serde_json::Value>,
    #[serde(default)]
    memories: BTreeMap<String, Array>,
    #[serde(default)]
    parameter_default_values: BTreeMap<String, String>,
}

#[derive(Deserialize)]
struct Port {
    direction: Direction,
    bits: Vec<serde::de::IgnoredAny>,
}

#[derive(Deserialize)]
struct Cell {
    #[serde(rename = "type")]
    kind: String,
}

#[derive(Deserialize)]
struct Array {
    width: u64,
    size: u64,
    #[serde(default)]
    attributes: BTreeMap<String, String>,
}

impl Netlist {
    pub fn read(data: &str, top: &str) -> Result<Self> {
        let netlist: Self = serde_json::from_str(data)
            .map_err(|e| error(format!("invalid Yosys JSON netlist: {e}")))?;
        if !netlist.creator.starts_with("Yosys ") || !netlist.modules.contains_key(top) {
            return Err(error(format!("Yosys did not emit the selected top {top}")));
        }
        Ok(netlist)
    }

    pub fn top(&self, name: &str) -> Result<&Module> {
        let top = self
            .modules
            .get(name)
            .ok_or_else(|| error(format!("missing Yosys module {name}")))?;
        if top.attributes.contains_key("blackbox")
            || top.cells.values().any(|cell| {
                self.modules.get(&cell.kind).is_some_and(|child| {
                    !child.attributes.contains_key("blackbox")
                        && !child.attributes.contains_key("whitebox")
                })
            })
        {
            return Err(error("expected a flattened, fully linked Yosys design"));
        }
        Ok(top)
    }
}

impl Module {
    pub fn cells(&self) -> BTreeMap<String, u64> {
        let mut counts = BTreeMap::new();
        for cell in self.cells.values() {
            *counts.entry(cell.kind.clone()).or_insert(0) += 1;
        }
        counts
    }

    pub fn memories(&self) -> Vec<Memory> {
        self.memories
            .iter()
            .map(|(name, array)| Memory {
                name: name.clone(),
                width: array.width,
                depth: array.size,
                source: array.attributes.get("src").cloned(),
            })
            .collect()
    }

    pub fn verify(
        &self,
        interface: &Interface,
        concrete: &ConcreteTop,
        mode: InstanceMode,
    ) -> Result<()> {
        if self.ports.len() != interface.ports.len() {
            return Err(error("Yosys and Syl disagree on the number of top ports"));
        }
        for port in &interface.ports {
            if self.ports.get(&port.name).is_none_or(|mapped| {
                mapped.direction != port.direction
                    || concrete.widths.get(&port.name).copied()
                        != u32::try_from(mapped.bits.len()).ok()
            }) {
                return Err(error(format!(
                    "Yosys and Syl disagree on port {}",
                    port.name
                )));
            }
        }
        for (name, value) in &concrete.parameters {
            let expected = match *value {
                ParameterValue::Nat(n) => n,
                ParameterValue::Bool(b) => u64::from(b),
            };
            let bits = match mode {
                InstanceMode::Template => {
                    self.parameter_default_values.get(name).map(String::as_str)
                }
                InstanceMode::Concrete => self
                    .attributes
                    .get(&syl_emit::bound_parameter_attribute(name))
                    .and_then(serde_json::Value::as_str),
            };
            let actual = bits.and_then(|bits| u64::from_str_radix(bits, 2).ok());
            if actual != Some(expected) {
                return Err(error(format!("Yosys and Syl disagree on parameter {name}")));
            }
        }
        Ok(())
    }
}
