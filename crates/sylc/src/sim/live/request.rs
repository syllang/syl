//! Bind every name, role and literal before touching any simulator state.
use super::Session;
use crate::{sim::json::PortMap, strict_json::Object};
use serde::Deserialize;
use std::collections::BTreeSet;
use syl_sim::{ClockEvent, HwDirection, MemId, SignalId, Value};

const MAX_NAMES: usize = 4096;
const MAX_BITS: u64 = 8 * 1024 * 1024;

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "lowercase", deny_unknown_fields)]
enum Request {
    Step {
        #[serde(default)]
        drive: PortMap<String>,
        #[serde(default)]
        clocks: Vec<String>,
        #[serde(default)]
        read: Vec<String>,
        #[serde(default)]
        expect: PortMap<String>,
        #[serde(default = "once")]
        repeat: u32,
    },
    Memory {
        path: String,
        address: u32,
        #[serde(default = "once")]
        count: u32,
    },
    Signals {
        #[serde(default)]
        prefix: String,
        #[serde(default)]
        offset: usize,
        #[serde(default = "default_limit")]
        limit: usize,
    },
    Describe {
        paths: Vec<String>,
    },
    Peek {
        read: Vec<String>,
    },
    Close {},
}

fn default_limit() -> usize {
    128
}

fn once() -> u32 {
    1
}

pub(super) type Observations = Vec<(String, SignalId)>;

pub(super) struct Step {
    pub drive: Vec<(SignalId, Value)>,
    pub rising: Vec<ClockEvent>,
    pub falling: Vec<ClockEvent>,
    pub read: Observations,
    pub expect: Vec<(String, SignalId, Value)>,
    pub repeat: u32,
}

pub(super) enum Action {
    Step(Step),
    Peek(Observations),
    Describe(Observations),
    Memory {
        id: MemId,
        words: std::ops::Range<u32>,
    },
    Signals {
        prefix: String,
        offset: usize,
        limit: usize,
    },
    Close,
}

fn check_count(n: usize) -> Result<(), String> {
    if n > MAX_NAMES {
        return Err(format!("expected at most {MAX_NAMES} entries per field"));
    }
    Ok(())
}

#[derive(Default)]
struct Budget(u64);

impl Budget {
    fn charge(&mut self, width: u32) -> Result<(), String> {
        self.0 += u64::from(width);
        if self.0 > MAX_BITS {
            return Err("request exceeds signal bit budget".into());
        }
        Ok(())
    }

    fn literal(&mut self, name: &str, bits: &str, width: u32) -> Result<Value, String> {
        self.charge(width)?;
        if bits.is_empty() || !bits.bytes().all(|b| matches!(b, b'0' | b'1' | b'x' | b'z')) {
            return Err(format!(
                "{name}: expected a nonempty string of 0, 1, x or z"
            ));
        }
        if bits.len() > width as usize
            || (bits.contains(['x', 'z']) && bits.len() != width as usize)
        {
            return Err(format!(
                "{name}: expected at most {width} bits (exactly {width} with x or z)"
            ));
        }
        Ok(bits.parse::<Value>()?.resized(width))
    }
}

impl Session<'_> {
    fn observe(
        &self,
        names: Vec<String>,
        mut budget: Option<&mut Budget>,
    ) -> Result<Observations, String> {
        check_count(names.len())?;
        let mut unique = BTreeSet::new();
        let mut entries = Vec::with_capacity(names.len());
        for name in names {
            if !unique.insert(name.clone()) {
                return Err(format!("duplicate signal {name}"));
            }
            let id = self.catalog.resolve(&name)?;
            if let Some(cost) = &mut budget {
                cost.charge(self.sim.design().signal(id).width)?;
            }
            entries.push((name, id));
        }
        Ok(entries)
    }

    pub(super) fn bind(&self, line: &[u8]) -> Result<Action, String> {
        let Object(request) =
            serde_json::from_slice::<Object<Request>>(line).map_err(|e| e.to_string())?;
        let mut budget = Budget::default();
        let (drive, clocks, read, expect, repeat) = match request {
            Request::Close {} => return Ok(Action::Close),
            Request::Memory {
                path,
                address,
                count,
            } => {
                // Storage already includes images and overlays at startup.
                // Reading it never requires settling combinational outputs.
                if !(1..=256).contains(&count) {
                    return Err("count must be in 1..=256".into());
                }
                let id = self.catalog.memories.resolve(&path)?;
                let memory = &self.sim.design().memories[id.0];
                let end = address
                    .checked_add(count)
                    .filter(|&end| end <= memory.depth)
                    .ok_or_else(|| {
                        format!(
                            "{path}: memory window out of range for depth {}",
                            memory.depth
                        )
                    })?;
                if u64::from(count) * u64::from(memory.width) > MAX_BITS {
                    return Err("request exceeds memory bit budget".into());
                }
                return Ok(Action::Memory {
                    id,
                    words: address..end,
                });
            }
            Request::Signals {
                prefix,
                offset,
                limit,
            } => {
                if !(1..=256).contains(&limit) {
                    return Err("limit must be in 1..=256".into());
                }
                return Ok(Action::Signals {
                    prefix,
                    offset,
                    limit,
                });
            }
            Request::Describe { paths } => return self.observe(paths, None).map(Action::Describe),
            Request::Peek { read } => {
                if self.step == 0 {
                    return Err("peek requires a settled step".into());
                }
                return self.observe(read, Some(&mut budget)).map(Action::Peek);
            }
            Request::Step {
                drive,
                clocks,
                read,
                expect,
                repeat,
            } => (drive.0, clocks, read, expect.0, repeat),
        };
        if !(1..=100_000).contains(&repeat) || self.step.checked_add(u64::from(repeat)).is_none() {
            return Err("repeat must be in 1..=100000 and fit the step counter".into());
        }
        check_count(drive.len())?;
        check_count(expect.len())?;
        check_count(clocks.len())?;
        let design = self.sim.design();
        let mut drives = Vec::new();
        for (name, bits) in drive {
            let port = self
                .ports
                .get(name.as_str())
                .ok_or_else(|| format!("unknown top port {name}"))?;
            if port.direction == HwDirection::Out {
                return Err(format!("cannot drive top output {name}"));
            }
            if self.clocks.contains_key(name.as_str()) {
                return Err(format!("use clocks to pulse {name}"));
            }
            let width = design.signal(port.signal).width;
            drives.push((port.signal, budget.literal(&name, &bits, width)?));
        }
        let mut seen = BTreeSet::new();
        let mut rising = Vec::new();
        let mut falling = Vec::new();
        for name in clocks {
            let id = *self
                .clocks
                .get(name.as_str())
                .ok_or_else(|| format!("unknown top clock {name}"))?;
            if !seen.insert(id) {
                return Err(format!("repeated clock {name}"));
            }
            rising.push(ClockEvent::Rising(id));
            falling.push(ClockEvent::Falling(id));
        }
        let read = self.observe(read, Some(&mut budget))?;
        let mut expected = Vec::new();
        let mut ids = BTreeSet::new();
        for (name, bits) in expect {
            let id = self.catalog.resolve(&name)?;
            if !ids.insert(id) {
                return Err(format!("repeated expectation for {name}"));
            }
            let value = budget.literal(&name, &bits, design.signal(id).width)?;
            expected.push((name, id, value));
        }
        Ok(Action::Step(Step {
            drive: drives,
            rising,
            falling,
            read,
            expect: expected,
            repeat,
        }))
    }
}
