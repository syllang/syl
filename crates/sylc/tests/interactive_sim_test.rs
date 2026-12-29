#[path = "interactive_sim_test/pulse_test.rs"]
mod pulse_test;

#[path = "interactive_sim_test/memory_test.rs"]
mod memory_test;

use serde_json::{Value, json};
use std::{fs, process::Command};

const CDC: &str = include_str!("../../../examples/std/cdc.syl");
const PIPELINE: &str = r#"cell Top<W:nat=4>(clk:in Clock,rst:in Reset<Async,ActiveLow>,i:in UInt<W>)->y:UInt<W> {
    reg q:UInt<W> reset(rst,0)
    next q:=i
    y:=q
    log("sample {i:b}")
}"#;

fn run(source: &str, top: &str, options: &[&str], input: &str, success: bool) -> Vec<Value> {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("dut_test.syl"), source).unwrap();
    run_in(dir.path(), top, options, input, success)
}

fn run_in(
    dir: &std::path::Path,
    top: &str,
    options: &[&str],
    input: &str,
    success: bool,
) -> Vec<Value> {
    let requests = dir.join("requests_test.jsonl");
    fs::write(&requests, input).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_sylc"))
        .current_dir(dir)
        .args([
            "sim",
            "dut_test.syl",
            "--top",
            top,
            "--interactive",
            "--diagnostics-format=json",
        ])
        .args(options)
        .stdin(fs::File::open(requests).unwrap())
        .output()
        .unwrap();
    let stdout = String::from_utf8(output.stdout).unwrap();
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert_eq!(output.status.success(), success, "{stdout}\n{stderr}");
    let lines: Vec<Value> = stdout
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let hello = lines.first().expect(&stderr);
    assert_eq!(hello["event"], "ready");
    assert_eq!(hello["schema_version"], 1);
    assert_eq!(hello["top"], top);
    if !success {
        let last = lines.last().unwrap();
        assert_eq!(last["ok"], false);
        assert_eq!(last["terminal"], true);
        let report: Value = serde_json::from_str(&stderr).unwrap();
        assert!(
            report["diagnostics"]
                .as_array()
                .unwrap()
                .iter()
                .any(|d| d["code"] == "E_SIM" && d["message"] == last["error"]["message"]),
            "{stderr}\n{last}"
        );
    }
    lines
}

#[test]
fn simultaneous_edges_sample_before_commit_and_repeat_checks_the_last_sample() {
    let r = run(
        CDC,
        "PulseSynchronizer",
        &[],
        r#"{"op":"describe","paths":["synced.stage1","PulseSynchronizer.synced.stage1"]}
{"op":"step","drive":{"src_rst":"1","dst_rst":"1","src_pulse":"0"},"clocks":["src_clk","dst_clk"],"read":["dst_pulse"]}
{"op":"step","drive":{"src_rst":"0","dst_rst":"0","src_pulse":"1"},"clocks":["dst_clk","src_clk"],"read":["toggle","synced.stage1","src_clk","dst_clk"]}
{"op":"step","drive":{"src_pulse":"0"},"clocks":["dst_clk"],"repeat":2,"expect":{"dst_pulse":"1"},"read":["dst_pulse"]}
{"op":"peek","read":["dst_pulse"]}
{"op":"step","clocks":["dst_clk"],"read":["dst_pulse"]}
{"op":"close"}
{"op":"step"}"#,
        true,
    );
    assert_eq!(r.len(), 8);
    assert_eq!(
        r[0]["ports"][0],
        json!({"name":"src_clk","direction":"in","width":1,"clock":true,"reset":null})
    );
    assert_eq!(r[0]["ports"][1]["reset"], "high");
    let stage = &r[1]["signals"][0];
    assert_eq!(stage["path"], "PulseSynchronizer.synced.stage1");
    assert_eq!(stage["width"], 1);
    assert_eq!(stage["kind"], "register");
    assert_eq!(stage, &r[1]["signals"][1]);
    assert_eq!(r[2]["values"]["dst_pulse"], "0");
    assert_eq!(
        r[3]["values"],
        json!({"toggle":"1","synced.stage1":"0","src_clk":"0","dst_clk":"0"})
    );
    assert_eq!(
        r[4],
        json!({"ok":true,"step":4,"cycle":4,"values":{"dst_pulse":"1"}})
    );
    assert_eq!(r[5], r[4]);
    assert_eq!(r[6]["values"]["dst_pulse"], "0");
    assert_eq!(r[7], json!({"ok":true}));
}

#[test]
fn no_implicit_reset_or_edge_and_four_state_values_keep_the_specialized_width() {
    let bits = format!("1xz{}", "1".repeat(62));
    let r = run(
        PIPELINE,
        "Top",
        &["--param", "W=65"],
        &format!(
            r#"{{"op":"step","read":["y"]}}
{{"op":"step","drive":{{"rst":"0","i":"11"}},"read":["q","Top.q","i"]}}
{{"op":"step","drive":{{"rst":"1","i":"{bits}"}},"read":["y"]}}
{{"op":"step","clocks":["clk"],"read":["y"],"expect":{{"Top.q":"{bits}"}}}}
{{"op":"peek","read":["q"]}}"#
        ),
        true,
    );
    assert_eq!(r.len(), 6);
    assert_eq!(r[0]["ports"][1]["reset"], "low");
    assert_eq!(r[0]["ports"][2]["width"], 65);
    assert_eq!(r[1]["values"]["y"], "x".repeat(65));
    assert_eq!(r[2]["values"]["q"], "0".repeat(65));
    assert_eq!(r[2]["values"]["Top.q"], r[2]["values"]["q"]);
    assert_eq!(r[2]["values"]["i"], format!("{}11", "0".repeat(63)));
    assert_eq!(r[3]["values"]["y"], "0".repeat(65));
    assert_eq!(r[3]["cycle"], 0);
    assert_eq!(r[4]["values"]["y"], bits);
    assert_eq!(r[5]["values"]["q"], bits);
    assert_eq!(r[5]["step"], 4);
    assert_eq!(r[5]["cycle"], 1);
}

#[test]
fn invalid_records_are_fully_rejected_before_drives_or_time_change() {
    let input = r#"{"op":"peek","read":["q"]}
{"op":"step","drive":{"i":"11","rst":"0"}}
bad
[]
{"op":"step","op":"close"}
{"op":"close","other":0}
{"op":"step","drive":{"i":"1","i":"0"}}
{"op":"step","drive":{"i":1}}
{"op":"step","drive":{"i":"XZZZ"}}
{"op":"step","drive":{"i":"0b1"}}
{"op":"step","drive":{"i":""}}
{"op":"step","drive":{"i":"00000"}}
{"op":"step","drive":{"i":"x"}}
{"op":"step","drive":{"clk":"1"}}
{"op":"step","drive":{"i":"0","q":"1"}}
{"op":"step","drive":{"Top.i":"0"}}
{"op":"step","drive":{"i":"0","y":"1"}}
{"op":"step","drive":{"i":"0"},"read":["unknown"]}
{"op":"step","drive":{"i":"0"},"read":["i","i"]}
{"op":"step","drive":{"i":"0"},"clocks":["clk","clk"]}
{"op":"step","drive":{"i":"0"},"clocks":["rst"]}
{"op":"step","drive":{"i":"0"},"expect":{"q":"0","Top.q":"0"}}
{"op":"step","drive":{"i":"0"},"expect":{"q":"zzz"}}
{"op":"step","drive":{"i":"0"},"expect":{"q":"0","q":"1"}}
{"op":"step","repeat":0}
{"op":"step","repeat":100001}
{"op":"step","repeat":1,"repeat":2}
{"op":"describe","paths":["Top.q","Top.q"]}
{"op":"describe","paths":["missing.q"]}
{"op":"unknown"}"#;
    let oversized = " ".repeat(1024 * 1024 + 1);
    let input = format!(
        "{input}\n{oversized}{{\"op\":\"step\"}}\n{{\"op\":\"peek\",\"read\":[\"i\",\"q\"]}}\n"
    );
    let r = run(PIPELINE, "Top", &[], &input, true);
    assert_eq!(r.len(), input.lines().count() + 1);
    assert_eq!(r[1]["error"]["code"], "invalid");
    assert_eq!(r[1]["step"], 0);
    assert_eq!(r[2]["ok"], true);
    for (index, response) in r.iter().enumerate().take(r.len() - 1).skip(3) {
        assert_eq!(
            response["error"]["code"], "invalid",
            "record {index}: {response}"
        );
        assert_eq!(response["error"]["phase"], "validate");
        assert_eq!(response["terminal"], false);
        assert_eq!(response["step"], 1);
        assert_eq!(response["cycle"], 0);
    }
    assert_eq!(
        r.last().unwrap(),
        &json!({"ok":true,"step":1,"cycle":0,"values":{"i":"0011","q":"0000"}})
    );
}

#[test]
fn mismatches_are_literal_terminal_and_report_the_committed_sample() {
    let r = run(
        PIPELINE,
        "Top",
        &[],
        r#"{"op":"step","drive":{"i":"xxzz","rst":"1"},"clocks":["clk"],"expect":{"Top.q":"xxzx"}}
{"op":"close"}"#,
        false,
    );
    assert_eq!(r.len(), 2);
    let error = &r[1]["error"];
    assert_eq!(error["code"], "mismatch");
    assert_eq!(error["phase"], "expect");
    assert_eq!(error["path"], "Top.q");
    assert_eq!(error["expected"], "xxzx");
    assert_eq!(error["actual"], "xxzz");
    assert_eq!(error["location"]["line"], 2);
    assert_eq!(r[1]["cycle"], 1);
    assert_eq!(r[1]["step"], 1);
}

#[test]
fn assertion_failure_identifies_the_uncommitted_edge() {
    let r = run(
        "cell Top(clk:in Clock,i:in Bit)-> y:Bit {\n    assert(i)\n    y:=i\n}",
        "Top",
        &[],
        r#"{"op":"step","drive":{"i":"1"},"clocks":["clk"]}
{"op":"step","drive":{"i":"0"},"clocks":["clk"],"repeat":5}
{"op":"close"}"#,
        false,
    );
    assert_eq!(r.len(), 3);
    assert_eq!(r[2]["cycle"], 1);
    assert_eq!(r[2]["step"], 2);
    let error = &r[2]["error"];
    assert_eq!(error["code"], "assertion");
    assert_eq!(error["phase"], "rising");
    assert_eq!(error["attempted_cycle"], 2);
    assert_eq!(error["location"]["line"], 2);
    assert!(error["path"].as_str().unwrap().starts_with("Top."));
}

#[test]
fn strict_modes_report_runtime_failures() {
    let r = run(PIPELINE, "Top", &["--fail-on-x"], r#"{"op":"step"}"#, false);
    assert_eq!(r[1]["error"]["code"], "runtime");
    assert_eq!(r[1]["error"]["path"], "y");
    assert_eq!(r[1]["error"]["actual"], "xxxx");
    let r = run(
        "cell Top(i:in Bit)->y:Bit {\n y:= select unique { i=>1,i=>0, default=>0,}\n}\n",
        "Top",
        &["--strict-unique"],
        r#"{"op":"step","drive":{"i":"1"}}"#,
        false,
    );
    assert_eq!(r[1]["error"]["code"], "runtime");
    assert_eq!(r[1]["error"]["phase"], "drive");
    assert_eq!(r[1]["error"]["location"]["line"], 2);
}

#[test]
fn released_inout_and_explicit_z_are_observable() {
    let r = run(
        "cell Top(pin:inout Bit)-> observed:Bit { observed:=pin }",
        "Top",
        &[],
        r#"{"op":"step","read":["observed"]}
{"op":"step","drive":{"pin":"1"},"read":["observed"]}
{"op":"step","drive":{"pin":"z"},"read":["observed"]}"#,
        true,
    );
    assert_eq!(r[0]["ports"][0]["direction"], "inout");
    assert_eq!(r[1]["values"]["observed"], "z");
    assert_eq!(r[2]["values"]["observed"], "1");
    assert_eq!(r[3]["values"]["observed"], "z");
}

#[test]
fn discovery_paginates_generated_paths_before_first_settle() {
    let source = r#"cell Leaf(y:out Bit) { signal local:Bit := 1 y := local }
         cell Top<N:nat=70>(y:out [N]Bit) {
             let lanes = for i in 0..N { place Leaf(y:y[i]) }
         }"#;
    let r = run(
        source,
        "Top",
        &[],
        r#"{"op":"signals"}
{"op":"signals","offset":128}
{"op":"signals","prefix":"","limit":256}
{"op":"signals","prefix":"Top.lanes[5].","limit":1}
{"op":"signals","prefix":"lanes[5].","offset":1,"limit":1}
{"op":"signals","prefix":"lanes[5]."}
{"op":"describe","paths":["lanes[5].local"]}
{"op":"signals","prefix":"local"}
{"op":"signals","offset":999999}
{"op":"signals","limit":0}
{"op":"signals","limit":257}
{"op":"signals","offset":-1}
{"op":"signals","prefix":null}
{"op":"peek","read":["y"]}
{"op":"step","read":["Top.lanes[5].local"]}"#,
        true,
    );
    assert_eq!(r.len(), 16);
    assert_eq!(r[1]["signals"].as_array().unwrap().len(), 128);
    assert_eq!(r[1]["next_offset"], 128);
    assert_eq!(r[2]["next_offset"], Value::Null);
    let all = r[3]["signals"].as_array().unwrap();
    assert_eq!(all.len(), 141);
    assert_eq!(all[0]["kind"], "port");
    assert_eq!(r[1]["signals"], json!(all[..128]));
    assert_eq!(r[2]["signals"], json!(all[128..]));
    assert_eq!(r[4]["next_offset"], 1);
    assert_eq!(r[5]["next_offset"], Value::Null);
    let lane = json!([r[4]["signals"][0], r[5]["signals"][0]]);
    assert_eq!(r[6]["signals"], lane);
    let local = &r[7]["signals"][0];
    assert_eq!(local["path"], "Top.lanes[5].local");
    assert_eq!(local["kind"], "signal");
    assert_eq!(local["source"]["range"]["start"]["line"], 0);
    assert!(
        local["source"]["uri"]
            .as_str()
            .unwrap()
            .ends_with("dut_test.syl")
    );
    assert!(lane.as_array().unwrap().contains(local));
    for empty in &r[8..10] {
        assert_eq!(empty, &json!({"ok":true,"signals":[],"next_offset":null}));
    }
    for invalid in &r[10..15] {
        assert_eq!(invalid["error"]["code"], "invalid");
        assert_eq!(invalid["step"], 0);
    }
    assert_eq!(r[15]["step"], 1);
    assert_eq!(r[15]["values"]["Top.lanes[5].local"], "1");
}

#[test]
fn log_capture_is_bounded_per_request_and_preserves_terminal_evidence() {
    let r = run(
        PIPELINE,
        "Top",
        &[],
        r#"{"op":"step","drive":{"rst":"1","i":"1"},"clocks":["clk"],"repeat":129}
{"op":"peek","read":["q"]}
{"op":"step"}
{"op":"step","clocks":["clk"],"expect":{"y":"0"}}"#,
        false,
    );
    assert_eq!(r.len(), 5);
    let logs = r[1]["logs"].as_array().unwrap();
    assert_eq!(logs.len(), 128);
    assert!(logs[0].as_str().unwrap().starts_with("[cycle 1]"));
    assert!(logs[127].as_str().unwrap().starts_with("[cycle 128]"));
    assert_eq!(r[1]["logs_truncated"], true);
    assert_eq!(r[1]["cycle"], 129);
    assert!(r[2].get("logs").is_none());
    assert!(r[3].get("logs").is_none());
    assert_eq!(r[4]["logs_truncated"], false);
    let last = r[4]["logs"].as_array().unwrap();
    assert_eq!(last.len(), 1);
    assert!(last[0].as_str().unwrap().starts_with("[cycle 130]"));
    assert!(last[0].as_str().unwrap().ends_with("sample 0001"));
}

#[test]
fn log_budget_counts_utf8_bytes_and_only_keeps_complete_lines() {
    let message = "語".repeat(300);
    let source = format!(r#"cell Top(clk: in Clock) {{ log("{message}") }}"#);
    let r = run(
        &source,
        "Top",
        &[],
        r#"{"op":"step","clocks":["clk"],"repeat":128}"#,
        true,
    );
    let lines = r[1]["logs"].as_array().unwrap();
    assert!((1..128).contains(&lines.len()));
    let mut bytes = 0;
    for line in lines {
        let text = line.as_str().unwrap();
        assert!(text.ends_with(&message));
        bytes += text.len();
    }
    assert!(bytes <= 65536);
    assert!(bytes + 1024 > 65536);
    assert_eq!(r[1]["logs_truncated"], true);
}

#[test]
fn greeting_binds_source_specialization_and_strict_flags_with_identical_ports() {
    let source = "cell Top<Invert:bool=false>(i:in Bit)-> y:Bit { if Invert { y := not i } else { y := i } }";
    let hello = |s: &str, options: &[&str]| run(s, "Top", options, "", true).remove(0);
    let base = hello(source, &[]);
    let strict = hello(source, &["--strict-unique", "--fail-on-x"]);
    let changed = hello(&source.replace("y := i", "y := 0"), &[]);
    let specialized = hello(source, &["--param", "Invert=true"]);
    assert_eq!(base["strict_unique"], false);
    assert_eq!(base["fail_on_x"], false);
    assert_eq!(strict["strict_unique"], true);
    assert_eq!(strict["fail_on_x"], true);
    for key in ["source_sha256", "memory_sha256"] {
        assert_eq!(base[key].as_str().unwrap().len(), 64);
        assert_eq!(base[key], strict[key]);
    }
    for other in [changed, specialized] {
        assert_eq!(other["ports"], base["ports"]);
        assert_ne!(other["source_sha256"], base["source_sha256"]);
        assert_eq!(other["memory_sha256"], base["memory_sha256"]);
    }
}

#[test]
fn greeting_covers_overlays_even_without_a_declared_memory_image() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("overlay_test.hex");
    let spec = format!("words={}", file.display());
    let load = |contents| {
        fs::write(&file, contents).unwrap();
        run(
            "cell Top() -> q: UInt<8> { mem words: [4] UInt<8> q:=mem_read_comb(words,2) }",
            "Top",
            &["--mem-init", &spec],
            r#"{"op":"step","read":["q"]}"#,
            true,
        )
    };
    let original = load("@2 5a");
    let equivalent = load("@02 5A // same words\n");
    let changed = load("@2 ff");
    assert_eq!(original[1]["values"]["q"], "01011010");
    assert_eq!(changed[1]["values"]["q"], "11111111");
    assert_eq!(original[0], equivalent[0]);
    assert_eq!(original[0]["source_sha256"], changed[0]["source_sha256"]);
    assert_ne!(original[0]["memory_sha256"], changed[0]["memory_sha256"]);
}

#[test]
fn moving_the_workspace_preserves_discovery_and_terminal_records() {
    let source = tempfile::tempdir().unwrap();
    let moved = tempfile::tempdir().unwrap();
    let record = |project: &tempfile::TempDir| {
        let dir = project.path();
        fs::create_dir(dir.join("units")).unwrap();
        fs::write(dir.join("syl.toml"), "[paths]\nworkspace_roots=['.']\n").unwrap();
        fs::write(
            dir.join("units/leaf_test.syl"),
            "cell Leaf(i:in Bit)-> y:Bit { signal value:Bit := i y := value }",
        )
        .unwrap();
        fs::write(dir.join("dut_test.syl"), "use units.leaf_test.Leaf\ncell Top(i:in Bit)-> y:Bit { let nested=place Leaf(i:i) y:=nested }").unwrap();
        run_in(
            dir,
            "Top",
            &[],
            r#"{"op":"signals"}
{"op":"describe","paths":["nested.value"]}
{"op":"step","drive":{"i":"0"},"expect":{"nested.value":"1"}}"#,
            false,
        )
    };
    let original = record(&source);
    assert_eq!(original, record(&moved));
    assert_eq!(original.len(), 4);
    assert_eq!(
        original[1]["signals"][0]["source"]["uri"],
        "syl-module:///dut_test.syl"
    );
    let leaf = "syl-module:///units/leaf_test.syl";
    assert_eq!(original[2]["signals"][0]["source"]["uri"], leaf);
    assert_eq!(original[3]["error"]["location"]["uri"], leaf);
}

#[test]
fn final_expectation_precedes_unknown_output_but_earlier_unknowns_still_stop_repeat() {
    let fail = |repeat| {
        let step = json!({"op":"step","expect":{"y":"0"},"repeat":repeat});
        run(PIPELINE, "Top", &["--fail-on-x"], &step.to_string(), false).remove(1)
    };
    // As in sim --stimulus, the last sample checks the user's own expectation
    // before the generic unknown-output rule.
    let last = fail(1);
    assert_eq!(last["error"]["code"], "mismatch");
    assert_eq!(last["error"]["expected"], "0000");
    assert_eq!(last["error"]["actual"], "xxxx");
    let early = fail(2);
    assert_eq!(early["step"], 1);
    assert_eq!(early["error"]["code"], "runtime");
    assert_eq!(early["error"]["actual"], "xxxx");
}

#[test]
fn non_strict_unique_warnings_stay_with_their_request_and_include_terminal_samples() {
    let source = "cell Top(clk:in Clock,i:in Bit)->y:Bit {\n y:= select unique { i=>1,i=>0, default=>0,}\n}\n";
    let r = run(
        source,
        "Top",
        &[],
        r#"{"op":"step","drive":{"i":"1"},"clocks":["clk"],"repeat":65}
{"op":"peek","read":["y"]}
{"op":"step","drive":{"i":"0"}}
{"op":"step","drive":{"i":"1"},"expect":{"y":"0"}}"#,
        false,
    );
    assert_eq!(r.len(), 5);
    assert_eq!(r[1]["step"], 65);
    assert_eq!(r[1]["warnings_truncated"], true);
    assert_eq!(r[1]["warnings"].as_array().unwrap().len(), 64);
    assert_eq!(r[2]["values"]["y"], "1");
    for quiet in &r[2..4] {
        assert!(quiet.get("warnings").is_none());
        assert!(quiet.get("warnings_truncated").is_none());
    }
    assert_eq!(r[4]["error"]["code"], "mismatch");
    assert_eq!(r[4]["warnings_truncated"], false);
    let last = r[4]["warnings"].as_array().unwrap();
    assert_eq!(last.len(), 1);
    assert_eq!(last[0]["code"], "W_SIM_UNIQUE");
    assert_eq!(last[0]["cycle"], 65);
    assert_eq!(last[0]["location"]["line"], 2);
    assert_eq!(last[0]["location"]["uri"], "syl-module:///dut_test.syl");
    assert!(last[0]["path"].as_str().unwrap().starts_with("Top."));
}

#[test]
fn warning_bytes_bound_long_hierarchy_names() {
    let name = "out".repeat(500);
    let source = format!(
        "cell Top(clk:in Clock,i:in Bit)->{name}:Bit {{\n {name}:=select unique {{ i=>1,i=>0,default=>0, }}\n}}"
    );
    let r = run(
        &source,
        "Top",
        &[],
        r#"{"op":"step","drive":{"i":"1"},"clocks":["clk"],"repeat":64}"#,
        true,
    );
    assert_eq!(r[1]["warnings_truncated"], true);
    let warnings = &r[1]["warnings"];
    assert!((1..64).contains(&warnings.as_array().unwrap().len()));
    assert!(warnings.to_string().len() <= 65536);
}
