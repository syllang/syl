//! Version 1 uses one UTF-8 JSON object per line and exactly one outstanding
//! request. Init and finish return empty outputs. Eval returns every output,
//! including each inout's own drive, as MSB-first packed four-state bits.
use super::{Sample, Target, process::Process};
use serde::{
    Deserialize, Deserializer,
    de::{self, MapAccess, Visitor},
};
use serde_json::{Value as Json, json};
use std::{collections::BTreeMap, fmt};
use syl_sim::{HwDirection, ParamValue, Simulator, Value};

const VERSION: u32 = 1;

pub(super) struct Client {
    process: Process,
    seq: u64,
    clocks: BTreeMap<String, Option<String>>,
    outputs: BTreeMap<String, u32>,
}

impl Client {
    pub fn init(process: Process, sim: &Simulator<'_>, target: Target<'_>) -> Result<Self, String> {
        let design = sim.design();
        let instance = &design.instances[target.id().0];
        let role = match target {
            Target::Extern(_) => "extern",
            Target::Reference => "reference",
        };
        let family = &design.families[instance.template.0];
        let mut client = Self {
            process,
            seq: 0,
            clocks: BTreeMap::new(),
            outputs: BTreeMap::new(),
        };
        let mut ports = BTreeMap::new();
        for port in &instance.ports {
            let width = design.signal(port.signal).width;
            let direction = match port.direction {
                HwDirection::In => "in",
                HwDirection::Out => "out",
                HwDirection::InOut => "inout",
                _ => return Err(format!("unsupported direction for {}", port.name)),
            };
            let clock = match target {
                Target::Extern(external) => external.clocks.contains(&port.signal),
                Target::Reference => {
                    port.direction != HwDirection::Out && sim.clock(&port.name).is_ok()
                }
            };
            if clock {
                if port.direction != HwDirection::In {
                    return Err(format!("model clock {} must be an input", port.name));
                }
                client.clocks.insert(port.name.clone(), None);
            }
            if port.direction != HwDirection::In {
                client.outputs.insert(port.name.clone(), width);
            }
            ports.insert(
                &port.name,
                json!({"width":width,"direction":direction,"clock":clock}),
            );
        }
        let parameters: BTreeMap<_, Json> = family
            .parameters
            .iter()
            .map(|(k, v)| {
                let value = match v {
                    ParamValue::Nat(n) => Json::from(*n),
                    ParamValue::Bool(b) => Json::from(*b),
                };
                (k, value)
            })
            .collect();
        client.exchange(
            "init",
            json!({
                "role":role, "path":instance.source.path,
                "module":family.module, "parameters":parameters, "ports":ports,
            }),
        )?;
        Ok(client)
    }

    pub fn eval(
        &mut self,
        inputs: &BTreeMap<String, Value>,
        sample: Option<&Sample>,
    ) -> Result<BTreeMap<String, Value>, String> {
        let inputs: BTreeMap<_, _> = inputs.iter().map(|(k, v)| (k, v.to_binary())).collect();
        // All clocks in one request transition simultaneously. The first
        // evaluation establishes levels and never fabricates a clock edge.
        let mut changes = BTreeMap::new();
        for (clock, previous) in &mut self.clocks {
            let level = inputs
                .get(clock)
                .ok_or_else(|| format!("missing clock input {clock}"))?;
            if let Some(old) = previous.replace(level.clone())
                && old != *level
            {
                changes.insert(clock.clone(), json!({"from":old, "to":level}));
            }
        }
        let mut request = json!({"inputs":inputs, "clock_changes":changes});
        if let Some(sample) = sample {
            request["sample"] = json!(sample);
        }
        self.exchange("eval", request)
    }

    pub fn finish(&mut self) -> Result<(), String> {
        self.exchange("finish", json!({})).map(|_| ())
    }

    fn exchange(&mut self, op: &str, mut body: Json) -> Result<BTreeMap<String, Value>, String> {
        let seq = self.seq;
        self.seq += 1;
        body["version"] = VERSION.into();
        body["seq"] = seq.into();
        body["op"] = op.into();
        let line = serde_json::to_vec(&body).map_err(|e| e.to_string())?;
        self.process
            .exchange(line, op == "finish")
            .and_then(|reply| self.decode(&reply, seq, op))
            .map_err(|e| format!("model {op} #{seq}: {e}"))
    }

    fn decode(&self, reply: &[u8], seq: u64, op: &str) -> Result<BTreeMap<String, Value>, String> {
        if !reply.trim_ascii_start().starts_with(b"{") {
            return Err("invalid model reply: expected a JSON object".into());
        }
        let reply: Reply =
            serde_json::from_slice(reply).map_err(|e| format!("invalid model reply: {e}"))?;
        if reply.version != VERSION || reply.seq != seq {
            return Err(format!(
                "expected version {VERSION}, seq {seq}; got version {}, seq {}",
                reply.version, reply.seq
            ));
        }
        if let Some(error) = reply.error {
            return Err(format!("model reported an error: {error}"));
        }
        let Outputs(mut outputs) = reply.outputs.ok_or("reply is missing outputs")?;
        let mut values = BTreeMap::new();
        if op == "eval" {
            for (name, width) in &self.outputs {
                let bits = outputs
                    .remove(name)
                    .ok_or_else(|| format!("missing model output {name}"))?;
                if bits.len() != *width as usize
                    || !bits.bytes().all(|b| matches!(b, b'0' | b'1' | b'x' | b'z'))
                {
                    return Err(format!(
                        "model output {name} must have width {width} using only 01xz"
                    ));
                }
                values.insert(name.clone(), bits.parse()?);
            }
        }
        if let Some(name) = outputs.keys().next() {
            return Err(format!("unexpected model output {name}"));
        }
        Ok(values)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Reply {
    version: u32,
    seq: u64,
    outputs: Option<Outputs>,
    error: Option<String>,
}

// Serde's ordinary map deserializer silently replaces duplicated keys.
struct Outputs(BTreeMap<String, String>);

impl<'de> Deserialize<'de> for Outputs {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct OutputVisitor;
        impl<'de> Visitor<'de> for OutputVisitor {
            type Value = Outputs;

            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("an object of output bit strings")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Outputs, A::Error> {
                let mut outputs = BTreeMap::new();
                while let Some((name, bits)) = map.next_entry::<String, String>()? {
                    if outputs.insert(name.clone(), bits).is_some() {
                        return Err(de::Error::custom(format!("duplicate model output {name}")));
                    }
                }
                Ok(Outputs(outputs))
            }
        }
        deserializer.deserialize_map(OutputVisitor)
    }
}
