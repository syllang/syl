use super::super::{Links, Result, links::Source, report::Recording, rtl::Rtl};
use super::{
    align::{Comparison, Pair, Selection},
    event::{Assertion, Expectation},
    stream::Side,
};
use crate::{cli_error, formal::WitnessInfo, output::write_stdout, source_map::SourceFile};
use serde::Serialize;
use std::{collections::BTreeMap, fmt::Write};
use syl_session::hardware::Bindings;
use syl_span::SourceId;

#[derive(Serialize)]
pub(super) struct Replay {
    pub file: String,
    pub schema_version: u32,
    #[serde(with = "syl_session::instance::parameters")]
    pub parameters: Bindings,
    #[serde(flatten)]
    pub origin: Origin,
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(super) enum Origin {
    FormalWitness {
        sha256: String,
        #[serde(flatten)]
        info: WitnessInfo,
    },
    TestCase {
        canonical_sha256: String,
        instance_sha256: String,
        memory_sha256: String,
        recorded_top: String,
        seed: String,
        stimulus_steps: usize,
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
pub(super) struct Report<'a> {
    pub kind: &'static str,
    pub schema_version: u32,
    pub status: &'static str,
    pub top: &'a str,
    pub clock: String,
    pub sources: Vec<SourceFile>,
    pub signals: Vec<Signal>,
    pub replay: Replay,
    pub assertion: Option<Assertion>,
    pub expectation: Option<Expectation>,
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
        let mut out = format!(
            "{}  {}  {} known pairs, {} pre-reset X pairs excluded\n",
            self.top,
            self.status,
            self.comparison.known_pairs,
            self.comparison.initial_x.len()
        );
        if let Some(assertion) = &self.assertion {
            out.push_str(&assertion.render());
            out.push_str("The failing edge has no post-update sample.\n");
        }
        if let Some(expectation) = &self.expectation {
            out.push_str(&expectation.render());
        }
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
        out.push_str("Only sampled values in this replay prefix were checked.\nPeer origin unverified. No proof or external model was run.\n");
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
