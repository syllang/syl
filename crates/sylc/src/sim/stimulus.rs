//! Resolve and check the entire trace before starting models or opening a VCD.
use super::{Result, error, json::PortMap, located};
use crate::strict_json::Object;
use serde::Deserialize;
use std::{collections::BTreeSet, fs, path::Path};
use syl_sim::{DomainId, HwDirection, Logic, SignalId, Simulator, Value};

#[derive(Deserialize)]
#[serde(untagged)]
enum Literal {
    UInt(u64),
    Bool(bool),
    Bits(String),
}

impl Literal {
    // Retain compact values here. A trace containing many small integers
    // driving a wide bus should only need a full-width copy at execution.
    fn value(self, width: u32) -> std::result::Result<Value, String> {
        let value = match self {
            Self::UInt(n) => Value::from_u64((64 - n.leading_zeros()).max(1), n),
            Self::Bool(b) => Value::from_u64(1, b.into()),
            Self::Bits(s) => s.parse()?,
        };
        if (width..value.width()).any(|i| value.bit(i) != Logic::Zero) {
            return Err(format!(
                "value would discard nonzero or unknown bits at width {width}"
            ));
        }
        Ok(value)
    }
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Fields {
    drive: PortMap<Literal>,
    clocks: Vec<String>,
    expect: PortMap<Literal>,
}

pub(super) struct PortValue {
    pub signal: SignalId,
    pub name: String,
    pub value: Value,
}

pub(super) struct Step {
    pub drive: Vec<PortValue>,
    pub clocks: Vec<DomainId>,
    pub expect: Vec<PortValue>,
}

impl Step {
    fn resolve(sim: &Simulator<'_>, step: usize, fields: Fields) -> Result<Self> {
        let values = |ports: PortMap<Literal>, field: &str| -> Result<Vec<PortValue>> {
            ports
                .0
                .into_iter()
                .map(|(name, literal)| {
                    let port = sim
                        .design()
                        .top_ports()
                        .iter()
                        .find(|p| p.name == name)
                        .ok_or_else(|| error(format!("step {step}: unknown top port {name}")))?;
                    let signal = port.signal;
                    let net = sim.design().signal(signal);
                    let problem = |reason: String| {
                        located(
                            net.source.span(),
                            format!("step {step}, {field}.{name}: {reason}"),
                        )
                    };
                    if field == "drive" {
                        if port.direction == HwDirection::Out {
                            return Err(problem("cannot drive a top output".into()));
                        }
                        if sim.clock(&name).is_ok() {
                            return Err(problem(format!("use clocks to pulse {name}")));
                        }
                    }
                    let value = literal.value(net.width).map_err(problem)?;
                    Ok(PortValue {
                        signal,
                        name,
                        value,
                    })
                })
                .collect()
        };
        let drive = values(fields.drive, "drive")?;
        let mut seen = BTreeSet::new();
        let mut clocks = Vec::new();
        for name in fields.clocks {
            let clock = sim
                .clock(&name)
                .map_err(|e| error(format!("step {step}: {e}")))?;
            if !seen.insert(clock) {
                return Err(error(format!("step {step}: repeated clock {name}")));
            }
            clocks.push(clock);
        }
        let expect = values(fields.expect, "expect")?;
        Ok(Self {
            drive,
            clocks,
            expect,
        })
    }
}

pub(super) fn load(path: &Path, sim: &Simulator<'_>) -> Result<Vec<Step>> {
    let bytes = fs::read(path).map_err(|e| error(format!("{}: {e}", path.display())))?;
    let steps: Vec<Object<Fields>> =
        serde_json::from_slice(&bytes).map_err(|e| error(format!("{}: {e}", path.display())))?;
    steps
        .into_iter()
        .enumerate()
        .map(|(i, Object(fields))| Step::resolve(sim, i, fields))
        .collect()
}
