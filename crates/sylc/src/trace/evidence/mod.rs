//! Connect a verified native counterexample to a second recording. A source
//! digest only identifies the inputs to compilation. Require the native dump
//! to match a fresh replay byte for byte before publishing any source links.
//! A peer recording remains unauthenticated, even if it has a matching header.
mod align;
mod report;
mod stream;

use super::{Budget, Links, Result, TraceArgs, error};
use crate::{cli_error, formal};
use align::Selection;
use report::{Assertion, Replay, Report, Waveform};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, path::Path};
use stream::{Reader, Side};
use syl_session::AnalysisSnapshot;
use syl_sim::SimDesign;

pub(super) fn run(
    args: &TraceArgs,
    snapshot: &AnalysisSnapshot,
    links: &Links<'_>,
    design: &SimDesign,
    witness: &Path,
) -> Result<()> {
    let top = links.top.as_str();
    let selection = Selection::new(design, args)?;
    let mut expected = Sha256::new();
    let mut digest = Sha256::new();
    let verified = formal::verify_witness(
        Reader::open(witness, &mut digest)?,
        top,
        design,
        snapshot,
        Some(&mut expected),
    )?;
    let replay = Replay::FormalWitness {
        file: witness.display().to_string(),
        schema_version: 1,
        sha256: format!("{:x}", digest.finalize()),
        info: verified.info,
    };
    let cycles = verified.failure.cycle;
    let options = selection.options(args);
    let mut budget = Budget::new(options.max_value_bytes);
    let mut left = Sha256::new();
    let mut right = Sha256::new();
    let mut native = Side::open((&args.vcd, None), &mut left, &options, links, &mut budget)?;
    let mut peer = Side::open(
        (
            args.compare
                .as_deref()
                .ok_or_else(|| error("evidence requires --compare"))?,
            options.compare_scope.as_deref(),
        ),
        &mut right,
        &options,
        links,
        &mut budget,
    )?;
    let comparison = align::compare(&mut native, &mut peer, &selection, cycles)?;
    let ticks = (native.time(), peer.time());
    let mut files = BTreeMap::new();
    let signals = report::signals(&native, &peer, &selection, links, &mut files)?;
    let native = native.finish()?;
    let peer = peer.finish()?;
    let actual = left.finalize();
    if actual != expected.finalize() {
        return Err(cli_error(
            "E_TRACE_STALE",
            "--vcd must be the exact native waveform from sylc replay for this counterexample",
        ));
    }
    let link = links.source(verified.failure.span, &mut files)?;
    let assertion = Assertion::new(verified.failure, cycles, ticks, design, link)?;
    let mut sources: Vec<_> = files.into_values().collect();
    sources.sort_unstable_by(|a, b| a.uri.cmp(&b.uri));
    Report {
        kind: "syl.trace-evidence",
        schema_version: 1,
        status: "matched_samples",
        top,
        clock: selection.clock,
        sources,
        signals,
        replay,
        assertion,
        native: Waveform {
            recording: native,
            sha256: format!("{actual:x}"),
        },
        peer: Waveform {
            recording: peer,
            sha256: format!("{:x}", right.finalize()),
        },
        comparison,
        limits: serde_json::json!({
            "scope": "finite_replay_prefix",
            "proof": "none",
            "solver_depth": null,
            "external_models": "not_run",
            "peer_origin": "unverified",
            "native_waveform": "exact_replay",
            "initial_state": "native_four_state",
            "final_post_update": "omitted_assertion_abort",
        }),
    }
    .publish(options.json, links)
}
