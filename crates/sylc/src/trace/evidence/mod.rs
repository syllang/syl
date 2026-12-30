//! Connect a verified native counterexample to a second recording. A source
//! digest only identifies the inputs to compilation. Require the native dump
//! to match a fresh replay byte for byte before publishing any source links.
//! A peer recording remains unauthenticated, even if it has a matching header.
mod align;
mod event;
mod report;
mod stream;

use super::{Budget, Input, Links, Result, TraceArgs, error};
use crate::{case::TestCase, cli_error, formal, instance::Concrete, project::Analysis};
use align::Selection;
use event::Failure;
use report::{Origin, Replay, Report, Waveform};
use sha2::{Digest, Sha256};
use std::{borrow::Cow, collections::BTreeMap, path::Path};
use stream::{Reader, Side};
use syl_session::AnalysisSnapshot;
use syl_sim::SimDesign;

struct Verified {
    replay: Replay,
    native: Sha256,
    failure: Failure,
    original_cycle: u64,
}

pub(super) fn witness(
    args: &TraceArgs,
    snapshot: &AnalysisSnapshot,
    links: &Links<'_>,
    design: &SimDesign,
    witness: &Path,
) -> Result<()> {
    if !design.externs.is_empty() {
        return Err(error("evidence does not execute or verify external models"));
    }
    let mut native = Sha256::new();
    let mut digest = Sha256::new();
    let verified = formal::verify_witness(
        Reader::open(witness, &mut digest)?,
        &links.top,
        design,
        snapshot,
        Some(&mut native),
    )?;
    if args.compare.is_none() {
        return query(args, links, native);
    }
    let failure = verified
        .failure
        .ok_or_else(|| error("a host property has no Syl assertion source to compare"))?;
    let replay = Replay {
        file: witness.display().to_string(),
        schema_version: 1,
        parameters: design.families[design.instances[0].template.0]
            .parameters
            .clone(),
        origin: Origin::FormalWitness {
            sha256: format!("{:x}", digest.finalize()),
            info: verified.info,
        },
    };
    compare(
        args,
        links,
        design,
        Verified {
            replay,
            native,
            original_cycle: failure.cycle,
            failure: Failure::Assertion(failure),
        },
    )
}

pub(super) fn case(args: &TraceArgs, analysis: &Analysis, path: &Path) -> Result<()> {
    let case = TestCase::read(path)?;
    case.validate_target(args.top.as_deref(), &args.params)?;
    let mut native = Sha256::new();
    // Use the scope returned by verified replay, including any verified change
    // of a standalone module prefix. Never let a capture choose source paths.
    let (observed, top) = case.verified_replay(analysis, Some(&mut native))?;
    let target = Concrete {
        top: Some(&top),
        parameters: Cow::Borrowed(case.instance.parameters()),
    };
    let (links, design) = Links::new(analysis, args, target)?;
    if args.compare.is_none() {
        return query(args, &links, native);
    }
    let original = case
        .expected
        .ok_or_else(|| error("test case has no expected failure"))?;
    let final_pulse = case.stimulus.last().is_some_and(|s| s.clocks.len() == 1);
    let failure = Failure::from_case(observed, final_pulse)?;
    let replay = Replay {
        file: path.display().to_string(),
        schema_version: 1,
        parameters: case.instance.parameters().clone(),
        origin: Origin::TestCase {
            canonical_sha256: case.sha256,
            instance_sha256: case.instance.digest(),
            memory_sha256: case.memory_sha256,
            recorded_top: case.top,
            seed: case.seed.to_string(),
            stimulus_steps: case.stimulus.len(),
        },
    };
    compare(
        args,
        &links,
        &design,
        Verified {
            native,
            replay,
            failure,
            original_cycle: original.cycle,
        },
    )
}

fn verify_bytes(actual: Sha256, expected: Sha256) -> Result<String> {
    let actual = actual.finalize();
    if actual != expected.finalize() {
        return Err(cli_error(
            "E_TRACE_STALE",
            "--vcd must be the exact native waveform from sylc replay for this counterexample",
        ));
    }
    Ok(format!("{actual:x}"))
}

// Without a comparison, the familiar syl.trace response still supports --at
// and --changes. The query reads and validates the entire VCD even for --at.
fn query(args: &TraceArgs, links: &Links<'_>, expected: Sha256) -> Result<()> {
    let mut digest = Sha256::new();
    let reader = Reader::open(&args.vcd, &mut digest)?;
    let input = Input::from_reader(&args.vcd, reader, None, args, Some(links))?;
    let mut report = super::query(input, args)?;
    verify_bytes(digest, expected)?;
    links.annotate(&mut report);
    crate::output::write_stdout(&report.render(args.json))
}

fn compare(
    args: &TraceArgs,
    links: &Links<'_>,
    design: &SimDesign,
    verified: Verified,
) -> Result<()> {
    let mut selection = Selection::new(design, args)?;
    if let Some(port) = verified.failure.expected_port() {
        selection.observed.insert(port.to_owned());
    }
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
    if let Some(port) = verified.failure.expected_port() {
        // Retain both the expected and the observed output in the report.
        budget.signal(native.width(port))?;
        budget.signal(native.width(port))?;
    }
    let comparison = align::compare(
        &mut native,
        &mut peer,
        &selection,
        &verified.failure,
        &mut budget,
    )?;
    let ticks = (native.time(), peer.time());
    let mut files = BTreeMap::new();
    let signals = report::signals(&native, &peer, &selection, links, &mut files)?;
    verified.failure.check(&native, links)?;
    let native = native.finish()?;
    let peer = peer.finish()?;
    let sha256 = verify_bytes(left, verified.native)?;
    let link = links.source(verified.failure.span(), &mut files)?;
    let (assertion, expectation) =
        verified
            .failure
            .locate(verified.original_cycle, ticks, design, link)?;
    let mut sources: Vec<_> = files.into_values().collect();
    sources.sort_unstable_by(|a, b| a.uri.cmp(&b.uri));
    let final_update = if assertion.is_some() {
        "omitted_assertion_abort"
    } else {
        "committed"
    };
    Report {
        kind: "syl.trace-evidence",
        schema_version: 1,
        status: "matched_samples",
        top: &links.top,
        clock: selection.clock,
        sources,
        signals,
        replay: verified.replay,
        assertion,
        expectation,
        native: Waveform {
            recording: native,
            sha256,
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
            "final_post_update": final_update,
        }),
    }
    .publish(options.json, links)
}
