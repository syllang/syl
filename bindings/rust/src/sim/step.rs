use crate::{Bits, Error, IntoBits, Result};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// One atomic request to the reference simulator.
///
/// The server validates all bindings before it drives the first input.
/// Combining related drives avoids transient intermediate inputs.
#[derive(Debug)]
#[must_use = "send the request with Session::apply"]
pub struct Step {
    drive: BTreeMap<String, Bits>,
    clocks: Vec<String>,
    read: Vec<String>,
    expect: BTreeMap<String, Bits>,
    repeat: u32,
    problem: Option<Error>,
}

impl Default for Step {
    fn default() -> Self {
        Self {
            drive: BTreeMap::new(),
            clocks: Vec::new(),
            read: Vec::new(),
            expect: BTreeMap::new(),
            repeat: 1,
            problem: None,
        }
    }
}

impl Step {
    /// Start with no drives or clock pulses. Even an empty step settles the design.
    pub fn new() -> Self {
        Self::default()
    }

    fn add(mut self, name: String, value: impl IntoBits, drive: bool) -> Self {
        if self.problem.is_some() {
            return self;
        }
        let values = if drive {
            &mut self.drive
        } else {
            &mut self.expect
        };
        match value.into_bits() {
            Ok(bits) => {
                if values.insert(name.clone(), bits).is_some() {
                    self.problem = Some(Error::Invalid(format!("duplicate signal {name}")));
                }
            }
            Err(error) => self.problem = Some(error),
        }
        self
    }

    /// Set a physical top input or its exact dotted path before the clock edges.
    pub fn drive(self, port: impl Into<String>, value: impl IntoBits) -> Self {
        self.add(port.into(), value, true)
    }

    /// Pulse a clock. Multiple clocks in a step fire as a single group.
    pub fn clock(mut self, port: impl Into<String>) -> Self {
        self.clocks.push(port.into());
        self
    }

    /// Pulse several clocks as a group.
    pub fn clocks(mut self, ports: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.clocks.extend(ports.into_iter().map(Into::into));
        self
    }

    /// Sample this port or internal signal after the final pulse settles.
    pub fn read(mut self, path: impl Into<String>) -> Self {
        self.read.push(path.into());
        self
    }

    /// Require exact four-state equality after the final pulse settles.
    pub fn expect(self, path: impl Into<String>, value: impl IntoBits) -> Self {
        self.add(path.into(), value, false)
    }

    /// Apply drives and clocks 1 through 100,000 times in one request.
    /// Only the last sample is read and checked. DUT assertions run every edge.
    pub fn repeat(mut self, count: u32) -> Self {
        self.repeat = count;
        self
    }

    pub(super) fn request(
        mut self,
        mut resolve: impl FnMut(&str) -> Result<Option<String>>,
    ) -> Result<Value> {
        if let Some(error) = self.problem {
            return Err(error);
        }
        if !(1..=100_000).contains(&self.repeat) {
            return Err(Error::Invalid("repeat must be in 1..=100000".into()));
        }
        if self.drive.keys().any(|name| name.contains('.')) {
            for (name, bits) in std::mem::take(&mut self.drive) {
                let pin = if name.contains('.') {
                    resolve(&name)?.unwrap_or(name)
                } else {
                    name
                };
                if self.drive.insert(pin.clone(), bits).is_some() {
                    return Err(Error::Invalid(format!("duplicate drive for {pin}")));
                }
            }
        }
        Ok(json!({
            "op":"step", "drive":self.drive, "read":self.read,
            "clocks":self.clocks, "expect":self.expect, "repeat":self.repeat,
        }))
    }
}

/// A settled observation. The requested spelling of every signal is preserved.
#[derive(Debug, Clone, Eq, PartialEq, Deserialize)]
pub struct Sample {
    /// Number of steps including combinational settles.
    pub step: u64,
    /// Number of committed rising-edge groups.
    pub cycle: u64,
    /// Exact values from this sample.
    pub values: BTreeMap<String, Bits>,
}

impl Sample {
    /// Read one of the requested signals.
    pub fn get(&self, path: &str) -> Result<&Bits> {
        self.values
            .get(path)
            .ok_or_else(|| Error::Invalid(format!("signal {path} was not sampled")))
    }
}
