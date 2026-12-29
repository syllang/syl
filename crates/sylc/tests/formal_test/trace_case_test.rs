use super::{Output, Project, Value, json, report, result};
use std::{fmt::Write, process::Command};

const DUT: &str = include_str!("../../../../examples/verification/backpressure_test.syl");
const PLAN: &str = include_str!("../../../../examples/verification/backpressure_test.json");

fn capture(source: &str, plan: &str) -> (Project, Value) {
    let p = Project::new(source);
    p.write("plan_test.json", plan);
    let out = p
        .command(&[
            "test",
            "--plan",
            "plan_test.json",
            "--case-out",
            "case_test.json",
            "--minimize",
            "--failure-vcd",
            "fault.vcd",
        ])
        .env("PATH", p.0.path())
        .output()
        .unwrap();
    result(&out, "FAIL", false);
    let case = serde_json::from_str(&p.read("case_test.json")).unwrap();
    (p, case)
}

fn query(p: &Project, extra: &[&str]) -> Output {
    p.command(&[
        "trace",
        "--manifest",
        "syl.toml",
        "--vcd",
        "fault.vcd",
        "--case",
        "case_test.json",
    ])
    .args(extra)
    .env("PATH", p.0.path())
    .output()
    .unwrap()
}

fn compare(p: &Project, clock: &str) -> Output {
    query(p, &["--compare", "peer.vcd", "--clock", clock])
}

fn monitor(case: &Value) -> String {
    let mut tb = String::from(
        r#"module Tb;
    reg clk=0, rst, active, ready;
    wire valid;
    wire [7:0] payload;
    BackpressureProbe BackpressureProbe(.*);
    initial begin
        $dumpfile("peer.vcd");
        $dumpvars(0, Tb.BackpressureProbe);
"#,
    );
    for step in case["stimulus"].as_array().unwrap() {
        assert_eq!(step["clocks"], json!(["clk"]));
        for (pin, value) in step["drive"].as_object().unwrap() {
            let bit = value.as_str().unwrap();
            assert!(matches!(pin.as_str(), "active" | "ready" | "rst"));
            assert!(matches!(bit, "0" | "1"));
            writeln!(tb, "        {pin}=1'b{bit};").unwrap();
        }
        tb.push_str("        #1 clk=1; #1 clk=0; #1;\n");
    }
    tb.push_str("        $finish;\n    end\nendmodule\n");
    tb
}

#[test]
fn the_reduced_case_distinguishes_two_independently_emitted_implementations_in_icarus() {
    for tool in ["iverilog", "vvp"] {
        if Command::new(tool).arg("-V").output().is_err() {
            assert!(
                std::env::var_os("SYL_REQUIRE_RTL").is_none(),
                "{tool} missing"
            );
            eprintln!("skipping RTL recording because {tool} is missing");
            return;
        }
    }
    let (p, case) = capture(DUT, PLAN);
    p.write("monitor_test.sv", &monitor(&case));
    let run = |program: &str, args: &[&str]| {
        let out = Command::new(program)
            .current_dir(p.0.path())
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{program}: {out:?}");
    };
    let trace = |map: &str| {
        query(
            &p,
            &[
                "--compare",
                "peer.vcd",
                "--compare-scope",
                "Tb",
                "--clock",
                "BackpressureProbe.clk",
                "--source-map",
                map,
            ],
        )
    };
    for inject in [true, false] {
        let name = if inject { "fault" } else { "fixed" };
        let rtl = format!("{name}_test.sv");
        run(
            env!("CARGO_BIN_EXE_sylc"),
            &[
                "emit",
                "--top",
                "BackpressureProbe",
                "--param",
                &format!("INJECT={inject}"),
                "--out",
                &rtl,
                "--source-map",
                &format!("{name}.map.json"),
            ],
        );
        run(
            "iverilog",
            &[
                "-g2012",
                "-DSYNTHESIS",
                "-s",
                "Tb",
                "-o",
                "monitor_test.vvp",
                &rtl,
                "monitor_test.sv",
            ],
        );
        run("vvp", &["monitor_test.vvp"]);
        let status = if inject {
            "matched_samples"
        } else {
            "different_samples"
        };
        let data = result(&trace("fault.map.json"), status, inject);
        assert_eq!(data["assertion"]["original_cycle"], 19);
        assert_eq!(data["assertion"]["native_tick"], "10");
        assert_eq!(data["assertion"]["phase"], "rising_pre_update");
        assert_eq!(data["limits"]["peer_origin"], "unverified");
        let diff = &data["comparison"]["first_difference"];
        if inject {
            assert!(diff.is_null());
        } else {
            assert_eq!(
                diff,
                &json!({
                    "path":"BackpressureProbe.payload","cycle":3,"phase":"after_rising",
                    "native_tick":"7","peer_tick":"7","native_value":"00000001","peer_value":"00000000"
                })
            );
        }
    }
    // The peer has matching port widths but its map binds the opposite parameter.
    let wrong = trace("fixed.map.json");
    assert!(wrong.stdout.is_empty());
    assert_eq!(report(&wrong)["diagnostics"][0]["code"], "E_TRACE_MAP");
}

#[test]
fn native_case_reuses_the_capture_scope_and_reports_both_cycles_and_the_verified_digests() {
    let (p, case) = capture(DUT, PLAN);
    let output = query(&p, &["--signal", "BackpressureProbe.payload", "--changes"]);
    assert!(output.status.success(), "{output:?}");
    let history: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(history["kind"], "syl.trace");
    assert_eq!(history["top"], "BackpressureProbe");
    assert_eq!(
        history["signals"][0]["changes"][2],
        json!({"time":"7","value":"00000001"})
    );
    let replay = p.run(&["replay", "--case", "case_test.json", "--vcd", "peer.vcd"]);
    result(&replay, "reproduced", true);
    assert_eq!(p.read("peer.vcd"), p.read("fault.vcd"));
    let evidence = result(
        &compare(&p, "BackpressureProbe.clk"),
        "matched_samples",
        true,
    );
    assert_eq!(evidence["kind"], "syl.trace-evidence");
    assert_eq!(evidence["replay"]["kind"], "test_case");
    assert_eq!(
        evidence["replay"]["parameters"],
        case["instance"]["parameters"]
    );
    assert_eq!(evidence["replay"]["seed"], "7");
    assert_eq!(evidence["replay"]["stimulus_steps"], 4);
    assert_eq!(evidence["replay"]["canonical_sha256"], case["sha256"]);
    for field in ["memory_sha256", "instance_sha256"] {
        assert_eq!(evidence["replay"][field], case[field]);
    }
    assert_eq!(evidence["assertion"]["original_cycle"], 19);
    assert_eq!(evidence["assertion"]["cycle"], 4);
    assert_eq!(evidence["assertion"]["phase"], "rising_pre_update");
    assert_eq!(evidence["assertion"]["path"], case["expected"]["path"]);
    assert_eq!(evidence["assertion"]["module"], case["instance"]["top"]);
    assert_eq!(evidence["assertion"]["source"]["byte_start"], 762);
    assert_eq!(evidence["assertion"]["native_tick"], "10");
    assert!(evidence["expectation"].is_null());
    assert_eq!(evidence["limits"]["peer_origin"], "unverified");
    assert_eq!(evidence["comparison"]["after_falling"], 0);
}

#[test]
fn incorrect_selectors_or_a_modified_tail_cannot_publish_native_history() {
    let (p, _) = capture(DUT, PLAN);
    for args in [["--top", "AnotherProbe"], ["--param", "INJECT=false"]] {
        let bad = query(&p, &args);
        assert_eq!(report(&bad)["diagnostics"][0]["code"], "E_REPLAY_MISMATCH");
        assert!(bad.stdout.is_empty());
    }
    for args in [["--witness", "w.json"], ["--instance", "i.json"]] {
        assert_eq!(query(&p, &args).status.code(), Some(2));
    }
    let missing_clock = query(&p, &["--compare", "peer.vcd"]);
    assert_eq!(report(&missing_clock)["diagnostics"][0]["code"], "E_CLI");
    p.write("fault.vcd", &format!("{}\n", p.read("fault.vcd")));
    let out = query(&p, &["--at", "1"]);
    assert_eq!(report(&out)["diagnostics"][0]["code"], "E_TRACE_STALE");
    assert!(out.stdout.is_empty());
}

#[test]
fn a_failed_output_expectation_keeps_the_final_update_and_the_settled_falling_sample() {
    let (p, case) = capture(
        "cell Probe(clk:in Clock, rst:in Reset, a:in Bit) -> q:Bit {
           reg data:Bit reset(rst,0)
           next data := a
           q := data
        }",
        r#"{"schema_version":1,"top":"Probe","clocks":{"clk":{"period":1}},
            "resets":{"rst":{"ticks":1}},"steps":[
            {"drive":{"a":0}},{"drive":{"a":1},"expect":{"q":0}}]}"#,
    );
    assert_eq!(case["kind"], "mismatch");
    let native = p.read("fault.vcd");
    let code = native
        .lines()
        .find(|s| s.ends_with(" q $end"))
        .unwrap()
        .split_whitespace()
        .nth(3)
        .unwrap();
    // Both rises agree. Only the observation after the last fall differs.
    p.write("peer.vcd", &format!("{native}0{code}\n"));
    let out = compare(&p, "Probe.clk");
    let evidence = result(&out, "different_samples", false);
    assert!(evidence["assertion"].is_null());
    let expectation = &evidence["expectation"];
    assert_eq!(expectation["phase"], "after_falling");
    assert_eq!(expectation["cycle"], 2);
    assert_eq!(expectation["native_tick"], "5");
    assert_eq!(expectation["expected"], "0");
    assert_eq!(expectation["observed"], "1");
    assert_eq!(expectation["path"], "Probe.q");
    assert_eq!(
        expectation["source"]["byte_start"],
        case["expected"]["location"]["byte_start"]
    );
    assert_eq!(evidence["limits"]["final_post_update"], "committed");
    let aligned = &evidence["comparison"];
    assert_eq!(aligned["after_rising"], 2);
    assert_eq!(aligned["after_falling"], 1);
    assert_eq!(aligned["first_difference"]["phase"], "after_falling");
    assert_eq!(aligned["first_difference"]["native_value"], "1");
    assert_eq!(aligned["first_difference"]["peer_value"], "0");
    p.write("peer.vcd", native.split_once("#5").unwrap().0);
    let truncated = compare(&p, "Probe.clk");
    assert_eq!(report(&truncated)["diagnostics"][0]["code"], "E_TRACE");
    assert!(truncated.stdout.is_empty());
}
