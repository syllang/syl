use super::input::Binding;
use serde::Serialize;
use std::fmt::Write;
use syl_sim::Value;

#[derive(Serialize)]
pub(super) struct Report {
    kind: &'static str,
    schema_version: u32,
    vcd: Recording,
    at: String,
    signals: Vec<Signal>,
}

#[derive(Serialize)]
pub(super) struct Recording {
    pub file: String,
    pub scope: Option<String>,
    pub timescale_fs: Option<String>,
    pub start: String,
    pub end: String,
}

#[derive(Serialize)]
pub(super) struct Signal {
    path: String,
    width: u32,
    vcd_path: String,
    code: String,
    range: Option<(i64, i64)>,
    value: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub changes: Option<Vec<Change>>,
}

#[derive(Clone, Serialize)]
pub(super) struct Change {
    pub time: String,
    pub value: String,
}

impl Signal {
    pub fn new(path: &str, binding: &Binding, value: Option<&Value>) -> Self {
        Self {
            path: path.to_owned(),
            width: binding.signal.width,
            vcd_path: binding.raw.clone(),
            code: binding.signal.code.clone(),
            range: binding.signal.range,
            value: value.map(Value::to_binary),
            changes: None,
        }
    }
}

impl Report {
    pub fn new(vcd: Recording, at: u64, signals: Vec<Signal>) -> Self {
        Self {
            kind: "syl.trace",
            schema_version: 1,
            vcd,
            at: at.to_string(),
            signals,
        }
    }

    pub fn render(&self, json: bool) -> String {
        if json {
            let mut output = serde_json::to_string(self).expect("serializable VCD report");
            output.push('\n');
            return output;
        }
        let mut output = format!(
            "{}  ticks {}..={}  sample #{}\n",
            self.vcd.file, self.vcd.start, self.vcd.end, self.at
        );
        for signal in &self.signals {
            writeln!(
                output,
                "{} = {}  ({} bits, code {:?})",
                signal.path,
                signal.value.as_deref().unwrap_or("<unrecorded>"),
                signal.width,
                signal.code
            )
            .unwrap();
            for change in signal.changes.iter().flatten() {
                writeln!(output, "  #{} {}", change.time, change.value).unwrap();
            }
        }
        output
    }
}
