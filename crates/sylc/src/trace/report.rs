use super::{input::Binding, links::Source, provenance::Provenance};
use serde::Serialize;
use std::fmt::Write;
use syl_sim::Value;

#[derive(Serialize)]
pub(super) struct Report {
    kind: &'static str,
    schema_version: u32,
    pub top: Option<String>,
    pub sources: Vec<crate::source_map::SourceFile>,
    vcd: Recording,
    at: String,
    pub signals: Vec<Signal>,
    pub comparison: Option<Comparison>,
    pub mismatch: Option<Mismatch>,
}

#[derive(Serialize)]
pub(super) struct Recording {
    pub file: String,
    pub provenance: Provenance,
    pub unmapped: usize,
    pub scope: Option<String>,
    pub timescale_fs: Option<String>,
    pub start: String,
    pub end: String,
}

#[derive(Serialize)]
pub(super) struct Signal {
    pub path: String,
    pub source: Option<Source>,
    pub rtl: Option<super::rtl::Rtl>,
    width: u32,
    vcd_path: String,
    code: String,
    range: Option<(i64, i64)>,
    value: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub changes: Option<Vec<Change>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub compared: Option<ComparedSignal>,
}

#[derive(Serialize)]
pub(super) struct ComparedSignal {
    pub vcd_path: String,
    pub code: String,
    pub value: String,
}

#[derive(Clone, Serialize)]
pub(super) struct Change {
    pub time: String,
    pub value: String,
}

#[derive(Serialize)]
pub(super) struct Comparison {
    pub vcd: Recording,
    pub at: String,
    pub alignment: &'static str,
    pub clock: Option<String>,
    pub samples: String,
    pub coverage: Coverage,
    pub equal: bool,
}

#[derive(Serialize)]
pub(super) struct Coverage {
    pub complete: bool,
    pub left_edges: Option<String>,
    pub right_edges: Option<String>,
    pub warning: Option<String>,
}

#[derive(Serialize)]
pub(super) struct Mismatch {
    pub path: String,
    pub alignment: &'static str,
    #[serde(flatten)]
    pub sample: Sample,
    pub context: Vec<Sample>,
}

impl Mismatch {
    pub fn description(&self) -> String {
        format!(
            "first mismatch at {} {} on {} (left #{} {}, right #{} {})",
            self.alignment,
            self.sample.time,
            self.path,
            self.sample.left_tick,
            self.sample.left,
            self.sample.right_tick,
            self.sample.right
        )
    }
}

#[derive(Clone, Serialize)]
pub(super) struct Sample {
    pub time: String,
    pub left_tick: String,
    pub right_tick: String,
    pub left: String,
    pub right: String,
}

impl Signal {
    pub fn new(path: &str, binding: &Binding, value: Option<&Value>) -> Self {
        Self {
            path: path.to_owned(),
            source: None,
            rtl: None,
            width: binding.signal.width,
            vcd_path: binding.raw.clone(),
            code: binding.signal.code.clone(),
            range: binding.signal.range,
            value: value.map(Value::to_binary),
            changes: None,
            compared: None,
        }
    }
}

impl Report {
    pub fn new(vcd: Recording, at: u64, signals: Vec<Signal>) -> Self {
        Self {
            kind: "syl.trace",
            schema_version: 1,
            top: None,
            sources: Vec::new(),
            vcd,
            at: at.to_string(),
            signals,
            comparison: None,
            mismatch: None,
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
        if let Some(top) = &self.top {
            writeln!(
                output,
                "Syl top {top}  source digest {}  {} unmapped",
                self.vcd.provenance.status, self.vcd.unmapped
            )
            .unwrap();
        }
        if let Some(other) = &self.comparison {
            writeln!(
                output,
                "{}  {} samples by {}  {}",
                other.vcd.file,
                other.samples,
                other.alignment,
                if other.equal { "equal" } else { "different" }
            )
            .unwrap();
            if let Some(warning) = &other.coverage.warning {
                writeln!(output, "  Incomplete coverage ({warning})").unwrap();
            }
            if self.top.is_some() {
                writeln!(
                    output,
                    "  source digest {}  {} unmapped",
                    other.vcd.provenance.status, other.vcd.unmapped
                )
                .unwrap();
            }
        }
        if self
            .signals
            .iter()
            .any(|signal| signal.rtl.as_ref().is_some_and(|rtl| rtl.file.is_some()))
        {
            writeln!(
                output,
                "RTL ranges use the regenerated output. Check file digests before navigation."
            )
            .unwrap();
        }
        if let Some(diff) = &self.mismatch {
            writeln!(output, "{}", diff.description()).unwrap();
            for entry in &diff.context {
                writeln!(
                    output,
                    "  {}  #{} {}  #{} {}",
                    entry.time, entry.left_tick, entry.left, entry.right_tick, entry.right
                )
                .unwrap();
            }
        }
        for signal in &self.signals {
            write!(
                output,
                "{} = {}  ({} bits, code {:?})",
                signal.path,
                signal.value.as_deref().unwrap_or("<unrecorded>"),
                signal.width,
                signal.code
            )
            .unwrap();
            if let Some(other) = &signal.compared {
                write!(output, "  compared {} = {}", other.vcd_path, other.value).unwrap();
            }
            output.push('\n');
            if let Some(source) = &signal.source {
                let start = source.location.range.start;
                writeln!(
                    output,
                    "  Syl {}:{}:{}",
                    source.location.uri,
                    start.line + 1,
                    start.character + 1
                )
                .unwrap();
            }
            if let Some(rtl) = &signal.rtl {
                let start = rtl.range.start;
                writeln!(
                    output,
                    "  RTL {}  {}:{}:{}",
                    rtl.path,
                    rtl.file.as_deref().unwrap_or("<stdout>"),
                    start.line + 1,
                    start.character + 1
                )
                .unwrap();
            }
            for change in signal.changes.iter().flatten() {
                writeln!(output, "  #{} {}", change.time, change.value).unwrap();
            }
        }
        output
    }
}
