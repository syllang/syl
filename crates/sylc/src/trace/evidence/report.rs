use super::super::{Links, Result, error, links::Source, report::Recording, rtl::Rtl};
use super::{
    align::{Comparison, Pair, Selection},
    stream::Side,
};
use crate::{cli_error, formal::WitnessInfo, output::write_stdout, source_map::SourceFile};
use serde::Serialize;
use std::{collections::BTreeMap, fmt::Write};
use syl_sim::{AssertionFailure, SimDesign};
use syl_span::SourceId;

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(super) enum Replay {
    FormalWitness {
        file: String,
        schema_version: u32,
        sha256: String,
        #[serde(flatten)]
        info: WitnessInfo,
    },
}

#[derive(Serialize)]
pub(super) struct Waveform {
    pub sha256: String,
    #[serde(flatten)]
    pub recording: Recording,
}

#[derive(Serialize)]
pub(super) struct Signal {
    path: String,
    width: u32,
    input: bool,
    native_path: String,
    peer_path: String,
    source: Source,
    native_rtl: Option<Rtl>,
}

pub(super) fn signals(
    native: &Side<'_>,
    peer: &Side<'_>,
    selection: &Selection,
    links: &Links<'_>,
    files: &mut BTreeMap<SourceId, SourceFile>,
) -> Result<Vec<Signal>> {
    selection
        .inputs
        .iter()
        .chain(&selection.observed)
        .map(|path| {
            Ok(Signal {
                path: path.to_owned(),
                width: native.width(path),
                input: selection.inputs.contains(path),
                native_path: native.raw(path).into(),
                peer_path: peer.raw(path).into(),
                source: links.source(links.span(path), files)?,
                native_rtl: links.generated(path),
            })
        })
        .collect()
}

#[derive(Serialize)]
pub(super) struct Assertion {
    id: usize,
    module: String,
    path: String,
    message: String,
    source: Source,
    original_cycle: u64,
    cycle: u64,
    phase: &'static str,
    native_tick: String,
    peer_tick: String,
}

impl Assertion {
    pub fn new(
        failure: AssertionFailure,
        original_cycle: u64,
        ticks: (u64, u64),
        design: &SimDesign,
        link: Source,
    ) -> Result<Self> {
        let source = &design.assertion(failure.assert_id).source;
        if source.path != failure.path || source.span() != failure.span {
            return Err(error("assertion does not identify its instantiated source"));
        }
        let template = design.instances[source.instance.0].template;
        Ok(Self {
            id: failure.assert_id.0,
            module: design.families[template.0].module.join("."),
            path: failure.path,
            message: failure.message,
            source: link,
            original_cycle,
            cycle: failure.cycle,
            phase: "rising_pre_update",
            native_tick: ticks.0.to_string(),
            peer_tick: ticks.1.to_string(),
        })
    }
}

#[derive(Serialize)]
pub(super) struct Report<'a> {
    pub kind: &'static str,
    pub schema_version: u32,
    pub status: &'static str,
    pub top: &'a str,
    pub clock: String,
    pub sources: Vec<SourceFile>,
    pub signals: Vec<Signal>,
    pub replay: Replay,
    pub assertion: Assertion,
    pub native: Waveform,
    pub peer: Waveform,
    pub comparison: Comparison,
    pub limits: serde_json::Value,
}

impl Report<'_> {
    pub fn publish(mut self, json: bool, links: &Links<'_>) -> Result<()> {
        let comparison = &self.comparison;
        let issue = if let Some(pair) = &comparison.first_input_conflict {
            self.status = "input_conflict";
            Some(("E_TRACE_INPUT", "different or unknown drive", pair))
        } else if let Some(pair) = &comparison.first_difference {
            self.status = "different_samples";
            Some(("E_TRACE_MISMATCH", "first known difference", pair))
        } else if let Some(pair) = &comparison.first_unknown {
            self.status = "indeterminate";
            Some(("E_TRACE_UNKNOWN", "unknown output or internal value", pair))
        } else if comparison.known_pairs == 0 {
            return Err(cli_error(
                "E_TRACE_UNKNOWN",
                "no known signal pairs in the replayed prefix",
            ));
        } else {
            None
        };
        let output = if json {
            format!(
                "{}\n",
                serde_json::to_string(&self).expect("serializable trace evidence")
            )
        } else {
            self.render()
        };
        write_stdout(&output)?;
        if let Some((code, reason, pair)) = issue {
            let mut diagnostic = cli_error(code, pair.description(reason));
            diagnostic.span = links.span(&pair.path);
            return Err(diagnostic);
        }
        Ok(())
    }

    fn render(&self) -> String {
        let assertion = &self.assertion;
        let mut out = format!(
            "{}  {}  {} known pairs, {} pre-reset X pairs excluded\n\
             Native replay hit {} on rise {} (original {}), before register updates at tick {}. The peer clock rose at tick {}.\n\
             {}  {} bytes {}..{}\n",
            self.top,
            self.status,
            self.comparison.known_pairs,
            self.comparison.initial_x.len(),
            assertion.path,
            assertion.cycle,
            assertion.original_cycle,
            assertion.native_tick,
            assertion.peer_tick,
            assertion.message,
            assertion.source.location.uri,
            assertion.source.location.byte_start,
            assertion.source.location.byte_end,
        );
        for (reason, sample) in [
            ("first known difference", &self.comparison.first_difference),
            ("unknown value", &self.comparison.first_unknown),
            (
                "different or unknown drive",
                &self.comparison.first_input_conflict,
            ),
        ] {
            if let Some(pair) = sample {
                let _ = writeln!(out, "{}", pair.description(reason));
            }
        }
        out.push_str("Only sampled values in this replay prefix were checked. The failing edge has no post-update sample.\nPeer origin unverified. No proof or external model was run.\n");
        out
    }
}

impl Pair {
    fn description(&self, reason: &str) -> String {
        format!(
            "{reason} on {} {} edge {} (native {} at tick {}, peer {} at tick {})",
            self.path,
            self.phase.description(),
            self.cycle,
            self.native_value,
            self.native_tick,
            self.peer_value,
            self.peer_tick,
        )
    }
}
