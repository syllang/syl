use super::{Output, Project, Value, json, report, result};
use sha2::{Digest, Sha256};

const WITNESS: &str = include_str!("counterexample_test.json");
const PAYLOAD: &str = "CheckedSkid.down.payload";

// Independent ticks and physical bus names. The peer commits an arbitrary
// output on rise four while the native reference stops before that update.
const PEER: &str = r#"$timescale 1ps $end
$scope module Tb $end
$scope module CheckedSkid $end
$var wire 1 C clk $end
$var wire 1 R rst $end
$var wire 1 D down_ready $end
$var wire 1 V up_valid $end
$var wire 8 P up_payload [7:0] $end
$var wire 8 O down_payload [7:0] $end
$upscope $end
$upscope $end
$enddefinitions $end
#100
0C 1R 0D 0V b0 P bx O
#110
1C b0 O
#120
0C
#130
0R 1V b10000000 P
#140
1C b10000000 O
#150
0C
#160
b0 P
#170
1C b0 O
#180
0C
#190
b10000000 P 0V
#200
1C b11111111 O
#210
0C
"#;

fn project() -> Project {
    let p = Project::stream();
    p.write("counterexample.json", WITNESS);
    p.write("peer.vcd", PEER);
    let out = p
        .command(&[
            "replay",
            "--manifest",
            "syl.toml",
            "--std-root",
            "fault",
            "--top",
            "CheckedSkid",
            "--witness",
            "counterexample.json",
            "--vcd",
            "native.vcd",
        ])
        .env("PATH", p.0.path())
        .output()
        .unwrap();
    result(&out, "reproduced", true);
    p
}

fn witness_query(p: &Project) -> std::process::Command {
    let mut command = p.command(&[
        "trace",
        "--manifest",
        "syl.toml",
        "--std-root",
        "fault",
        "--top",
        "CheckedSkid",
        "--vcd",
        "native.vcd",
        "--witness",
        "counterexample.json",
    ]);
    command.env("PATH", p.0.path());
    command
}

fn query(p: &Project, args: &[&str]) -> Output {
    witness_query(p)
        .args([
            "--compare",
            "peer.vcd",
            "--compare-scope",
            "Tb",
            "--clock",
            "CheckedSkid.clk",
        ])
        .args(args)
        .output()
        .unwrap()
}

fn evidence(p: &Project) -> Output {
    query(p, &["--signal", PAYLOAD])
}

fn code(out: &Output, expected: &str) -> Value {
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    let diag = &report(out)["diagnostics"][0];
    assert_eq!(diag["code"], expected, "{out:?}");
    diag.clone()
}

fn hash(value: &str) -> String {
    format!("{:x}", Sha256::digest(value.as_bytes()))
}

#[test]
fn a_single_witness_sample_still_requires_the_entire_exact_replay() {
    let p = project();
    let early = || {
        witness_query(&p)
            .args(["--signal", PAYLOAD, "--at", "7"])
            .output()
            .unwrap()
    };
    let sampled = early();
    assert!(sampled.status.success(), "{sampled:?}");
    let trace: Value = serde_json::from_slice(&sampled.stdout).unwrap();
    assert_eq!(trace["kind"], "syl.trace");
    assert_eq!(trace["signals"][0]["value"], "00000000");
    assert_eq!(trace["vcd"]["provenance"]["status"], "verified");

    p.write("native.vcd", &format!("{}\n", p.read("native.vcd")));
    let bad = early();
    code(&bad, "E_TRACE_STALE");
    assert!(bad.stdout.is_empty());
}

#[test]
fn verifies_a_finite_prefix_and_locates_the_instantiated_pre_update_assertion_without_tools() {
    let p = project();
    let r = result(&evidence(&p), "matched_samples", true);
    assert_eq!(r["kind"], "syl.trace-evidence");
    let schema: Value = serde_json::from_str(include_str!(
        "../../../../api/trace-evidence-v1.schema.json"
    ))
    .unwrap();
    for field in schema["required"].as_array().unwrap() {
        assert!(r.get(field.as_str().unwrap()).is_some(), "missing {field}");
    }
    assert_eq!(r["native"]["provenance"]["status"], "verified");
    assert_eq!(r["peer"]["provenance"]["status"], "unverified");
    assert_eq!(r["native"]["sha256"], hash(&p.read("native.vcd")));
    assert_eq!(r["peer"]["sha256"], hash(PEER));
    assert_eq!(r["peer"]["timescale_fs"], "1000");
    assert_eq!(r["native"]["timescale_fs"], "1000000");
    assert_eq!(r["limits"]["scope"], "finite_replay_prefix");
    assert_eq!(r["limits"]["proof"], "none");
    assert!(r["limits"]["solver_depth"].is_null());
    assert_eq!(r["limits"]["external_models"], "not_run");
    assert_eq!(r["limits"]["peer_origin"], "unverified");
    assert_eq!(r["limits"]["final_post_update"], "omitted_assertion_abort");
    let original: Value = serde_json::from_str(WITNESS).unwrap();
    let replay = &r["replay"];
    assert_eq!(replay["kind"], "formal_witness");
    assert_eq!(replay["sha256"], hash(WITNESS));
    assert_eq!(replay["witness_steps"], 5);
    assert_eq!(replay["ignored_initial_bits"], 35);
    assert_eq!(replay["environment"], original["environment"]);
    let failure = &r["assertion"];
    for field in ["cycle", "path", "message", "module"] {
        assert_eq!(failure[field], original["expected"][field]);
    }
    assert_eq!(failure["id"], 1);
    assert_eq!(failure["phase"], "rising_pre_update");
    assert_eq!(failure["native_tick"], "10");
    assert_eq!(failure["peer_tick"], "200");
    assert_eq!(
        failure["source"]["sha256"],
        hash(&p.read("src/design_test.syl"))
    );
    assert_eq!(failure["source"]["range"]["start"]["line"], 13);
    assert_eq!(failure["source"]["byte_start"], 470);
    assert_eq!(failure["source"]["byte_end"], 575);
    assert_eq!(
        r["comparison"],
        json!({
            "before_rising": 4, "after_rising": 3, "after_falling": 0, "known_pairs": 6, "initial_x": [PAYLOAD],
            "first_input_conflict": null, "first_difference": null, "first_unknown": null,
        })
    );
    let pins = r["signals"].as_array().unwrap();
    assert_eq!(pins.iter().filter(|pin| pin["input"] == true).count(), 4);
    let output = pins.iter().find(|pin| pin["path"] == PAYLOAD).unwrap();
    assert_eq!(output["peer_path"], "Tb.CheckedSkid.down_payload");
    assert_eq!(output["native_path"], PAYLOAD);
    assert!(!output["source"].is_null());
    assert!(output["native_rtl"].is_null());
}

#[test]
fn distinguishes_setup_and_post_update_even_when_only_the_setup_disagrees() {
    let p = project();
    for (peer, tick, phase, native) in [
        (
            PEER.replace("#160\nb0 P", "#160\nb0 P b0 O"),
            "160",
            "before_rising",
            "6",
        ),
        (
            PEER.replace("#170\n1C b0 O", "#170\n1C b1 O"),
            "170",
            "after_rising",
            "7",
        ),
    ] {
        p.write("peer.vcd", &peer);
        let out = evidence(&p);
        let r = result(&out, "different_samples", false);
        let diag = code(&out, "E_TRACE_MISMATCH");
        let diff = &r["comparison"]["first_difference"];
        assert_eq!(diff["path"], PAYLOAD);
        assert_eq!(diff["cycle"], 3);
        assert_eq!(diff["phase"], phase);
        assert_eq!(diff["native_tick"], native);
        assert_eq!(diff["peer_tick"], tick);
        let signal = r["signals"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["path"] == PAYLOAD)
            .unwrap();
        assert_eq!(
            signal["source"]["byte_start"],
            diag["location"]["byte_start"]
        );
        assert_eq!(signal["source"]["uri"], diag["location"]["uri"]);
    }
}

#[test]
fn input_disagreement_masks_later_output_comparisons_even_for_unselected_pins() {
    let p = project();
    for (before, changed, path, cycle, phase) in [
        ("1R", "0R", "rst", 1, "before_rising"),
        ("0D", "xD", "down.ready", 1, "before_rising"),
        ("1V", "0V", "up.valid", 2, "before_rising"),
        ("#140\n1C", "#140\n1C b0 P", "up.payload", 2, "after_rising"),
        ("#200\n1C", "#200\n1C 1D", "down.ready", 4, "at_rising"),
    ] {
        p.write("peer.vcd", &PEER.replace(before, changed));
        let out = evidence(&p);
        code(&out, "E_TRACE_INPUT");
        let r = result(&out, "input_conflict", false);
        let sample = &r["comparison"]["first_input_conflict"];
        assert_eq!(sample["path"], format!("CheckedSkid.{path}"));
        assert_eq!(sample["cycle"], cycle);
        assert_eq!(sample["phase"], phase);
        assert!(r["comparison"]["first_difference"].is_null());
    }
}

#[test]
fn unknowns_outside_matching_initial_reset_x_are_inconclusive() {
    let p = project();
    for peer in [
        PEER.replace("bx O", "b0 O"),
        PEER.replace("bx O", "bz O"),
        PEER.replace("#110\n1C b0 O", "#110\n1C bx O"),
        PEER.replace("#170\n1C b0 O", "#170\n1C bz O"),
    ] {
        p.write("peer.vcd", &peer);
        let out = evidence(&p);
        code(&out, "E_TRACE_UNKNOWN");
        let r = result(&out, "indeterminate", false);
        assert_eq!(r["comparison"]["first_unknown"]["path"], PAYLOAD);
    }
}

#[test]
fn copied_digest_or_nonreproducing_witness_cannot_publish_links() {
    let p = project();
    let vcd = p.read("native.vcd");
    // Change an unselected internal clock while keeping every header byte.
    let modified = vcd.replace("#10\n1s0\n1s11", "#10\n1s0\n0s11");
    assert_ne!(modified, vcd);
    p.write("native.vcd", &modified);
    let out = evidence(&p);
    code(&out, "E_TRACE_STALE");
    assert!(out.stdout.is_empty());
    p.write("native.vcd", &vcd);
    p.write(
        "counterexample.json",
        &WITNESS.replace(".assert[1]", ".assert[0]"),
    );
    let out = evidence(&p);
    code(&out, "E_REPLAY_MISMATCH");
    assert!(out.stdout.is_empty());
}

#[test]
fn rejects_partial_coverage_spurious_edges_invalid_tail_and_vacuous_or_unbounded_selection() {
    let p = project();
    for peer in [
        PEER.replace("#200\n1C", "#200\n0C"),
        format!("{PEER}#220\n1C\n"),
        format!("{PEER}#220\nxC\n"),
        format!("{PEER}#220\n1BAD\n"),
        PEER.replace("0C 1R", "1C 1R"),
        PEER.replace(" down_ready ", " other "),
    ] {
        p.write("peer.vcd", &peer);
        let out = evidence(&p);
        code(&out, "E_TRACE");
        assert!(out.stdout.is_empty());
    }
    p.write("peer.vcd", PEER);
    code(&query(&p, &["--signal", "CheckedSkid.rst"]), "E_TRACE");
    code(&query(&p, &["--edge", "falling"]), "E_TRACE");
    code(
        &query(&p, &["--signal", PAYLOAD, "--max-value-bytes", "20"]),
        "E_TRACE_LIMIT",
    );
}

#[test]
fn a_wide_port_can_consume_the_budget_again_for_a_second_distinct_event() {
    let p = project();
    // Each side selects eleven input bits and the eight-bit payload. Retaining
    // a pair for both an X and a later difference adds two more 16-byte pairs.
    p.write(
        "peer.vcd",
        &PEER
            .replace("bx O", "b0 O")
            .replace("1C b10000000 O", "1C b0 O"),
    );
    let limited = |n: &str| query(&p, &["--signal", PAYLOAD, "--max-value-bytes", n]);
    let out = limited("69");
    code(&out, "E_TRACE_LIMIT");
    assert!(out.stdout.is_empty());
    let r = result(&limited("70"), "different_samples", false);
    assert_eq!(r["comparison"]["first_unknown"]["cycle"], 1);
    assert_eq!(r["comparison"]["first_difference"]["cycle"], 2);
}

#[test]
fn cannot_treat_an_external_cell_as_a_verified_native_implementation() {
    let p = Project::new("extern cell Top(clk: in Clock, d: in Bit) -> y: Bit");
    let out = p
        .command(&[
            "trace",
            "--top",
            "Top",
            "--vcd",
            "no.vcd",
            "--compare",
            "peer.vcd",
            "--clock",
            "Top.clk",
            "--witness",
            "counterexample.json",
        ])
        .env("PATH", p.0.path())
        .output()
        .unwrap();
    let diag = code(&out, "E_TRACE");
    assert!(
        diag["message"]
            .as_str()
            .unwrap()
            .contains("external models"),
        "{diag}"
    );
}

#[test]
fn instance_selected_witness_and_native_vcd_share_one_canonical_assertion_identity() {
    let p = Project::stream();
    let run = |command: &str, args: &[&str]| {
        p.command(&[command, "--manifest", "syl.toml", "--std-root", "fault"])
            .args(args)
            .env("PATH", p.0.path())
            .output()
            .unwrap()
    };
    let export = run(
        "instance",
        &["--top", "CheckedSkid", "--out", "selected.json"],
    );
    assert!(export.status.success(), "{export:?}");
    let selected: Value = serde_json::from_str(&p.read("selected.json")).unwrap();
    let top = selected["top"].as_str().unwrap();
    assert_eq!(top, "design_test.CheckedSkid");
    p.write("canonical.json", &WITNESS.replace("CheckedSkid", top));
    let shared = [
        "--instance",
        "selected.json",
        "--witness",
        "canonical.json",
        "--vcd",
        "native.vcd",
    ];
    let replay = result(&run("replay", &shared), "reproduced", true);
    p.write("peer.vcd", PEER);
    let extra = [
        "--compare",
        "peer.vcd",
        "--compare-scope",
        "Tb",
        "--clock",
        &format!("{top}.clk"),
        "--signal",
        &format!("{top}.down.payload"),
    ];
    let output = run("trace", &[&shared[..], &extra[..]].concat());
    let evidence = result(&output, "matched_samples", true);
    assert_eq!(evidence["top"], top);
    assert_eq!(evidence["assertion"]["path"], replay["failure"]["path"]);
    assert_eq!(
        evidence["assertion"]["path"],
        format!("{top}.HoldOnStall_0.assert[1]")
    );
}
