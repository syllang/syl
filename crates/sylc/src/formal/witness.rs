//! Decode the strict single-clock subset emitted by SMTBMC for our wrapper.
//! Yosys packs the first signal at the least-significant end of each row.
use super::{Result, memory::InitialWords, plan::Environment, replay::invalid};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io,
    path::Path,
};
use syl_sim::{HwDirection, SimDesign};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Trace {
    format: String,
    generator: String,
    #[serde(deserialize_with = "super::schema::objects")]
    clocks: Vec<Clock>,
    #[serde(deserialize_with = "super::schema::objects")]
    signals: Vec<Signal>,
    #[serde(deserialize_with = "super::schema::objects")]
    steps: Vec<Row>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Clock {
    path: Vec<String>,
    edge: String,
    offset: u32,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Signal {
    path: Vec<String>,
    width: u32,
    offset: u32,
    init_only: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Row {
    bits: String,
}

/// The portable array accepted by `sylc sim --stimulus`, including wide values.
#[derive(Serialize)]
pub(super) struct Step {
    pub drive: BTreeMap<String, String>,
    clocks: Vec<String>,
}

impl Signal {
    fn symbolic_internal(&self) -> bool {
        let [scope, name] = self.path.as_slice() else {
            return false;
        };
        !self.init_only
            && scope == "\\_witness_"
            && name
                .strip_prefix("\\anyseq_auto_setundef_cc_")
                .and_then(|s| s.split_once("_execute_"))
                .is_some_and(|(line, id)| line.parse::<u64>().is_ok() && id.parse::<u64>().is_ok())
    }
}

impl Trace {
    pub fn read(path: &Path) -> io::Result<Self> {
        super::schema::read(File::open(path)?).map_err(io::Error::other)
    }

    pub fn symbolic_internal_count(&self) -> usize {
        self.signals
            .iter()
            .filter(|s| s.symbolic_internal())
            .count()
    }

    pub fn initial_bits(&self) -> u64 {
        self.signals
            .iter()
            .filter(|s| s.init_only)
            .map(|s| u64::from(s.width))
            .sum()
    }

    pub fn decode(&self, design: &SimDesign, env: &Environment) -> Result<Vec<Step>> {
        // Standalone replay still requires concrete binary rows throughout.
        self.decode_with_memories(design, env, &InitialWords::new())
            .map(|(steps, _)| steps)
    }

    pub fn validate_cover(
        &self,
        design: &SimDesign,
        env: &Environment,
        words: &InitialWords,
    ) -> Result<(usize, usize)> {
        let (steps, unspecified) = self.decode_with_memories(design, env, words)?;
        Ok((steps.len(), unspecified))
    }

    fn decode_with_memories(
        &self,
        design: &SimDesign,
        env: &Environment,
        words: &InitialWords,
    ) -> Result<(Vec<Step>, usize)> {
        if self.format != "Yosys Witness Trace" || self.generator != "smtbmc" {
            return Err(invalid("expected a Yosys Witness Trace from smtbmc"));
        }
        let [clock] = self.clocks.as_slice() else {
            return Err(invalid("expected a single witness clock"));
        };
        if clock.edge != "posedge"
            || clock.offset != 0
            || clock.path != [format!("\\{}", env.clock)]
        {
            return Err(invalid(format!(
                "expected posedge witness clock {}",
                env.clock
            )));
        }
        if self.steps.is_empty() {
            return Err(invalid("empty witness"));
        }
        let mut ports = design
            .top_ports()
            .iter()
            .filter(|p| p.direction == HwDirection::In)
            .filter(|p| {
                env.synchronous_reset
                    .as_ref()
                    .is_none_or(|r| r.port != p.name)
            })
            .map(|p| (p.name.as_str(), design.signal(p.signal).width))
            .collect::<BTreeMap<_, _>>();
        let mut names = BTreeSet::new();
        let mut fields = Vec::new();
        for signal in &self.signals {
            if signal.width == 0 || signal.offset != 0 || !names.insert(&signal.path) {
                return Err(invalid(format!(
                    "invalid or duplicate witness signal {:?}",
                    signal.path
                )));
            }
            if signal.init_only {
                // No private initial value is forced into the native simulator.
                // A witness depending on arbitrary initial state must independently
                // reproduce with four-state semantics or be rejected.
                if signal.path.len() < 2 || signal.path.iter().any(String::is_empty) {
                    return Err(invalid("expected an internal init-only witness signal"));
                }
                fields.push(None);
                continue;
            }
            // Yosys setundef can expose anonymous choices for unused or
            // undefined memory accesses. Consume the bits without driving
            // internal nets. Only an independent four-state replay can pass.
            if signal.symbolic_internal() {
                fields.push(None);
                continue;
            }
            let [path] = signal.path.as_slice() else {
                return Err(invalid("unexpected internal witness driver"));
            };
            let name = path
                .strip_prefix('\\')
                .ok_or_else(|| invalid("expected a Yosys port identifier"))?;
            if ports.remove(name) != Some(signal.width) {
                return Err(invalid(format!(
                    "unexpected witness input or width for {name}"
                )));
            }
            fields.push(Some(name));
        }
        if let Some(name) = ports.keys().next() {
            return Err(invalid(format!("missing witness input {name}")));
        }
        let mut steps = Vec::new();
        let mut unspecified = 0;
        for (index, row) in self.steps.iter().enumerate() {
            let mut bits = row.bits.as_str();
            if !bits.bytes().all(|b| matches!(b, b'0' | b'1' | b'?')) {
                return Err(invalid(format!(
                    "unknown or invalid witness bit in row {index}"
                )));
            }
            let mut drive = BTreeMap::new();
            for (signal, field) in self.signals.iter().zip(&fields) {
                if signal.init_only && index != 0 {
                    continue;
                }
                // YW omits the leading run of '?' from the packed row.
                // Only complete, independently verified initial words qualify.
                let unobserved =
                    || signal.init_only && words.get(&signal.path) == Some(&signal.width);
                if bits.is_empty() && unobserved() {
                    unspecified += signal.width as usize;
                    continue;
                }
                let at = bits
                    .len()
                    .checked_sub(signal.width as usize)
                    .ok_or_else(|| invalid(format!("short witness row {index}")))?;
                let (rest, value) = bits.split_at(at);
                bits = rest;
                if value.contains('?') {
                    if !unobserved() || !value.bytes().all(|bit| bit == b'?') {
                        return Err(invalid(format!(
                            "unspecified witness bit in row {index} for {:?}",
                            signal.path
                        )));
                    }
                    unspecified += value.len();
                }
                if let Some(name) = field
                    && *name != env.clock
                {
                    drive.insert((*name).to_owned(), value.to_owned());
                }
            }
            if !bits.is_empty() {
                return Err(invalid(format!("extra bits in witness row {index}")));
            }
            if let Some(reset) = &env.synchronous_reset {
                let high = (index < reset.cycles as usize) == reset.active_high;
                drive.insert(reset.port.clone(), u8::from(high).to_string());
            }
            steps.push(Step {
                drive,
                clocks: vec![env.clock.clone()],
            });
        }
        Ok((steps, unspecified))
    }
}
