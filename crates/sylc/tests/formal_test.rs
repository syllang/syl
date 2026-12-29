use serde_json::{Value, json};
use std::{
    fs,
    path::Path,
    process::{Command, Output},
};
use tempfile::TempDir;

const SIMPLE: &str = r#"
cell Top(clk: in Clock, rst: in Reset, a: in Bit) -> y: Bit {
    reg q: Bit reset(rst, 0)
    next q := a
    y := q
    assert(not (q and not q), "impossible")
}
cell Empty(clk: in Clock, a: in Bit) -> y: Bit { y := a }
"#;

struct Project(TempDir);

impl Project {
    fn new(source: &str) -> Self {
        let p = Self(tempfile::tempdir().unwrap());
        p.write("syl.toml", "[paths]\nworkspace_roots = ['src']");
        p.write("src/design_test.syl", source);
        p
    }

    fn write(&self, file: &str, content: &str) {
        let path = self.0.path().join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }

    fn read(&self, file: &str) -> String {
        fs::read_to_string(self.0.path().join(file)).unwrap()
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut cli = Command::new(env!("CARGO_BIN_EXE_sylc"));
        cli.current_dir(self.0.path())
            .args(args)
            .args(["--json", "--diagnostics-format", "json"]);
        cli
    }

    fn run(&self, args: &[&str]) -> Output {
        self.command(args).output().unwrap()
    }

    fn stream() -> Self {
        Self::with_skid(include_str!("formal_test/stream_test.syl"))
    }

    fn with_skid(source: &str) -> Self {
        let p = Self::new(source);
        let skid = include_str!("../../../examples/std/skid.syl");
        let broken = skid.replace(
            "push and (not valid or pop) => up.payload",
            "push => up.payload",
        );
        assert_ne!(skid, broken, "the injected fault must change the source");
        for (name, source) in [("golden", skid), ("fault", broken.as_str())] {
            p.write(&format!("{name}/skid.syl"), source);
            p.write(
                &format!("{name}/stream.syl"),
                include_str!("../../../examples/std/stream.syl"),
            );
        }
        p
    }
}

fn tools_available() -> bool {
    for tool in ["sby", "yosys", "yosys-smtbmc", "yices-smt2"] {
        if Command::new(tool).arg("--version").output().is_err() {
            assert!(
                std::env::var_os("SYL_REQUIRE_FORMAL").is_none(),
                "{tool} missing"
            );
            eprintln!("skipping real solver integration because {tool} is missing");
            return false;
        }
    }
    true
}

fn report(out: &Output) -> Value {
    serde_json::from_slice(&out.stderr).unwrap_or_else(|e| panic!("{e}: {out:?}"))
}

fn result(out: &Output, expected: &str, success: bool) -> Value {
    assert_eq!(
        out.status.code(),
        Some(if success { 0 } else { 1 }),
        "{out:?}"
    );
    let diagnostics = report(out);
    assert_eq!(diagnostics["schema_version"], 1);
    assert_eq!(
        diagnostics["diagnostics"].as_array().unwrap().is_empty(),
        success,
        "{out:?}"
    );
    let value: Value =
        serde_json::from_slice(&out.stdout).unwrap_or_else(|e| panic!("{e}: {out:?}"));
    assert_eq!(value["schema_version"], 1);
    assert_eq!(value["status"], expected, "{out:?}");
    value
}

#[test]
fn requires_instantiated_properties_a_valid_role_and_visible_cycles() {
    let p = Project::new(SIMPLE);
    for (args, fragment) in [
        (
            &["prove", "--top", "Empty"][..],
            "no instantiated Syl assertions",
        ),
        (&["prove", "--top", "Top", "--depth", "1"], "after reset"),
        (
            &["prove", "--top", "Top", "--reset-cycles", "0"],
            "at least one",
        ),
        (
            &["prove", "--top", "Top", "--assume-stream", "y"],
            "y_valid",
        ),
        (&["cover", "--top", "Top"], "--goal"),
        (&["cover", "--top", "Top", "--goal", "a"], "top output"),
        (&["cover", "--top", "Top", "--goal", "y || 1"], "top output"),
        (&["cover", "--top", "Top", "--cover-stream", "y"], "y_valid"),
        (
            &[
                "cover",
                "--top",
                "Empty",
                "--goal",
                "y",
                "--reset-cycles",
                "1",
            ],
            "top reset",
        ),
        (
            &["--out", "a.sv", "prove", "--top", "Top"],
            "unexpected emit",
        ),
    ] {
        let out = p.run(args);
        assert_eq!(out.status.code(), Some(1), "{out:?}");
        assert!(
            report(&out)["diagnostics"][0]["message"]
                .as_str()
                .unwrap()
                .contains(fragment),
            "{out:?}"
        );
        assert!(!p.0.path().join("target").exists());
    }
    let p = Project::stream();
    for args in [
        &["prove", "--assume-stream", "down"][..],
        &["prove", "--assume-stream", "up", "--assume-stream", "up"],
        &["cover", "--cover-stream", "up"],
    ] {
        let out = p
            .command(args)
            .args(["--top", "CheckedSkid", "--std-root", "golden"])
            .output()
            .unwrap();
        assert_eq!(
            report(&out)["diagnostics"][0]["code"],
            "E_FORMAL",
            "{out:?}"
        );
    }
}

#[test]
fn explicit_inputs_and_manifest_generate_reproducible_jobs_even_when_sby_is_missing() {
    let p = Project::new(SIMPLE);
    for (inputs, dir) in [
        (&["src/design_test.syl"][..], "first run"),
        (&["--manifest", "syl.toml"], "second"),
    ] {
        let out = p
            .command(&["prove", "--top", "Top", "--out-dir", dir])
            .args(inputs)
            .env("PATH", p.0.path())
            .output()
            .unwrap();
        let value = result(&out, "missing_tool", false);
        assert!(value["message"].as_str().unwrap().contains("sby"));
        assert_eq!(
            value["environment"]["hold_valid_and_payload_after_stall"],
            json!([])
        );
        assert_eq!(value["environment"]["synchronous_reset"]["cycles"], 1);
        assert_eq!(report(&out)["diagnostics"][0]["code"], "E_FORMAL_TOOL");
    }
    for file in ["formal.sby", "design.sv", "harness.sv", "result.json"] {
        assert_eq!(
            p.read(&format!("first run/{file}")),
            p.read(&format!("second/{file}"))
        );
    }
    let script = p.read("second/formal.sby");
    assert!(script.contains("-DFORMAL -DSYNTHESIS"));
    assert!(script.contains("select -assert-count 1 t:$assert"));
    assert!(script.contains("select -assert-count 0 t:$assume"));
    assert!(!p.read("second/design.sv").contains("module Empty"));
}

#[test]
fn never_reuses_an_output_tree_or_truncates_a_protected_input() {
    let p = Project::new(SIMPLE);
    p.write("old/run/status", "PASS 0 0");
    let root = p.0.path();
    fs::hard_link(root.join("src/design_test.syl"), root.join("old/design.sv")).unwrap();
    for dir in ["old", "src", "src/design_test.syl", "syl.toml"] {
        let out = p.run(&["prove", "--top", "Top", "--out-dir", dir]);
        assert_eq!(out.status.code(), Some(1), "{out:?}");
        assert_eq!(report(&out)["diagnostics"][0]["code"], "E_IO");
        assert_eq!(p.read("src/design_test.syl"), SIMPLE);
        assert_eq!(p.read("old/run/status"), "PASS 0 0");
    }
}

#[cfg(unix)]
#[test]
fn missing_evidence_inconsistent_status_unknown_and_timeouts_fail_closed() {
    use std::os::unix::fs::PermissionsExt;
    let p = Project::new(SIMPLE);
    let exe = |name: &str, script: &str| {
        p.write(name, &format!("#!/bin/sh\n{script}\n"));
        fs::set_permissions(p.0.path().join(name), fs::Permissions::from_mode(0o755)).unwrap();
    };
    for tool in ["yosys", "yosys-smtbmc", "yices-smt2"] {
        exe(tool, "exit 1");
    }
    // Even a successful engine summary and a post-reset goal event require
    // a well-formed witness of the right length for the selected design.
    for trace in [
        json!({}),
        json!({
            "format":"Yosys Witness Trace","generator":"smtbmc",
            "clocks":[{"path":["\\clk"], "edge":"posedge","offset":0}],
            "signals":[
                {"path":["\\clk"],"width":1,"offset":0,"init_only":false},
                {"path":["\\a"],"width":1,"offset":0,"init_only":false}
            ],
            "steps":[{"bits":"10"}]
        }),
    ] {
        exe(
            "sby",
            &format!(
                r#"/bin/mkdir -p run/engine_0 run/model
echo 'PASS 0 0' >run/status
echo 'engine_0 (smtbmc --presat yices) returned pass' >run/PASS
echo '; yosys-smt2-cover 0 test harness.sv:2' >run/model/design_smt2.smt2
echo 'Reached cover statement in step 1 at SylFormalHarness: harness.sv:2
Status: passed' >run/engine_0/logfile.txt
printf '%s\n' '{trace}' >run/engine_0/trace0.yw"#
            ),
        );
        let out = p
            .command(&["cover", "--top", "Empty", "--goal", "y"])
            .env("PATH", p.0.path())
            .output()
            .unwrap();
        let value = result(&out, "error", false);
        let reason = if trace.get("steps").is_some() {
            "cover witness length"
        } else {
            "missing field"
        };
        assert!(
            value["message"].as_str().unwrap().contains(reason),
            "{value}"
        );
    }
    for (script, expected) in [
        ("exit 0", "error"),
        ("/bin/mkdir run; echo PASS 0 0 >run/status; exit 0", "error"),
        ("/bin/mkdir run; echo PASS 0 0 >run/status; exit 2", "error"),
        (
            "/bin/mkdir run; echo UNKNOWN 4 0 >run/status; exit 4",
            "unknown",
        ),
        (
            "/bin/mkdir run; echo TIMEOUT 8 0 >run/status; exit 8",
            "timeout",
        ),
        ("exec /bin/sleep 15", "timeout"),
    ] {
        exe("sby", script);
        let out = p
            .command(&["prove", "--top", "Top", "--timeout", "1"])
            .env("PATH", p.0.path())
            .output()
            .unwrap();
        result(&out, expected, false);
    }
}

#[test]
fn real_sby_proves_covers_and_finds_a_stream_overwrite() {
    if !tools_available() {
        return;
    }
    let p = Project::stream();
    for (args, variant, expected, success) in [
        (&["prove"][..], "golden", "proved", true),
        (&["prove", "--bmc"], "golden", "bounded", true),
        (
            &["cover", "--cover-stream", "down"],
            "golden",
            "covered",
            true,
        ),
        (&["prove", "--bmc"], "fault", "failed", false),
    ] {
        let out = p
            .command(args)
            .args([
                "--top",
                "CheckedSkid",
                "--std-root",
                variant,
                "--assume-stream",
                "up",
                "--depth",
                "8",
                "--out-dir",
                expected,
            ])
            .output()
            .unwrap();
        let value = result(&out, expected, success);
        assert_eq!(value["assertions"].as_array().unwrap().len(), 2);
        assert_eq!(
            value["environment"]["hold_valid_and_payload_after_stall"],
            json!(["up"])
        );
        assert_eq!(value["solver_depth"], 9);
        let dir = p.0.path().join(expected);
        if expected == "covered" {
            assert_eq!(value["cover_cycle"], 4);
            assert!(dir.join("run/engine_0/trace0.yw").is_file());
            let model = fs::read_to_string(dir.join("run/model/design_smt2.smt2")).unwrap();
            assert_eq!(model.matches("; yosys-smt2-assert ").count(), 2);
            assert!(dir.join("sby-version.log").is_file());
        } else if !success {
            assert!(dir.join("run/engine_0/trace.yw").is_file());
            assert_eq!(value["native_replay"]["status"], "reproduced", "{value}");
            assert_eq!(value["native_replay"]["failure"]["cycle"], 4);
            assert_eq!(report(&out)["diagnostics"][0]["location"]["start_line"], 14);
            let replay = p.run(&[
                "replay",
                "--top",
                "CheckedSkid",
                "--std-root",
                "fault",
                "--witness",
                "failed/counterexample.json",
            ]);
            assert_eq!(result(&replay, "reproduced", true)["stimulus_steps"], 4);
            assert_eq!(report(&out)["diagnostics"][0]["code"], "E_FORMAL_ASSERTION");
        }
    }
}

#[test]
fn real_sby_distinguishes_unreached_and_covered_output_goals() {
    if !tools_available() {
        return;
    }
    let p = Project::new(SIMPLE);
    for (depth, expected, success) in [("2", "unreached", false), ("3", "covered", true)] {
        let out = p.run(&["cover", "--top", "Top", "--goal", "y", "--depth", depth]);
        let result = result(&out, expected, success);
        assert!(
            p.0.path()
                .join(Path::new(result["out_dir"].as_str().unwrap()))
                .join("result.json")
                .is_file()
        );
        if success {
            assert_eq!(result["cover_cycle"], 3);
        }
    }
}

#[test]
fn rejects_unsupported_clock_and_reset_semantics_before_invoking_sby() {
    for (source, fragment) in [
        ("cell Top(a:in Bit)->y:Bit { y:=a }", "exactly one"),
        (
            "cell Top<A:Domain, B:Domain>(a:in Clock<A>, b:in Clock<B>, x:in Bit)->y:Bit { y:=x }",
            "exactly one",
        ),
        (
            "cell Top(c:in Clock, n:in Reset<Async,ActiveLow>, x:in Bit)->y:Bit { y:=x }",
            "synchronous reset",
        ),
    ] {
        let out = Project::new(source).run(&["cover", "--top", "Top", "--goal", "y"]);
        assert_eq!(out.status.code(), Some(1), "{out:?}");
        assert!(
            report(&out)["diagnostics"][0]["message"]
                .as_str()
                .unwrap()
                .contains(fragment),
            "{out:?}"
        );
    }
}

#[path = "formal_test/replay_test.rs"]
mod replay_test;
#[path = "formal_test/trace_case_test.rs"]
mod trace_case_test;
#[path = "formal_test/trace_evidence_test.rs"]
mod trace_evidence_test;
#[path = "formal_test/workflow_test.rs"]
mod workflow_test;

#[test]
fn rejects_reachable_high_impedance_before_running_the_solver() {
    for rhs in [
        "z<Bit>()",
        "select priority { a => z<Bit>(), default => 1, }",
    ] {
        let source = format!(
            r#"cell Top(clk:in Clock, a:in Bit) -> y:Bit {{
            signal v: Bit := {rhs}
            y := v
            assert(not (v and not v), "tautology only in two-state logic")
        }}"#
        );
        let p = Project::new(&source);
        let out = p
            .command(&["prove", "--top", "Top", "--bmc"])
            .env("PATH", p.0.path())
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(1));
        let diagnostic = &report(&out)["diagnostics"][0];
        assert_eq!(diagnostic["code"], "E_FORMAL", "{out:?}");
        assert!(
            diagnostic["message"]
                .as_str()
                .unwrap()
                .contains("high-impedance")
        );
        assert_eq!(diagnostic["location"]["start_line"], 2);
    }
}

#[test]
fn open_generate_emits_both_branches_but_counts_only_selected_assertions() {
    let p = Project::new(
        r#"
cell Guard(clk: in Clock, a: in Bit) -> y: Bit {
    y := a
    assert(not (a and not a), "guard")
}
cell Bypass(a: in Bit) -> y: Bit { y := a }
cell Unused(clk: in Clock, a: in Bit) { assert(a, "unrelated") }
cell Top<ENABLE: bool>(clk: in Clock, a: in Bit) -> y: Bit {
    if ENABLE {
        let checked = place Guard(clk: clk, a: a)
        y := checked
    } else {
        let raw = place Bypass(a: a)
        y := raw
    }
}
"#,
    );
    let prove = |param| {
        p.command(&["prove", "--top", "Top", "--param", param])
            .env("PATH", p.0.path())
            .output()
            .unwrap()
    };
    let disabled = prove("ENABLE=false");
    assert_eq!(disabled.status.code(), Some(1));
    assert!(
        report(&disabled)["diagnostics"][0]["message"]
            .as_str()
            .unwrap()
            .contains("no instantiated Syl assertions"),
        "{disabled:?}"
    );
    let active = result(&prove("ENABLE=true"), "missing_tool", false);
    assert_eq!(active["assertions"].as_array().unwrap().len(), 1);
    let dir = active["out_dir"].as_str().unwrap();
    let sv = p.read(&format!("{dir}/design.sv"));
    for name in ["Guard", "Bypass", "Top"] {
        assert!(sv.contains(&format!("module {name}")), "{sv}");
    }
    assert!(!sv.contains("Unused"));
    if tools_available() {
        result(
            &p.run(&[
                "prove",
                "--top",
                "Top",
                "--param",
                "ENABLE=true",
                "--bmc",
                "--depth",
                "2",
            ]),
            "bounded",
            true,
        );
    }
}

#[test]
fn rejects_ambiguous_formal_top_and_resolves_a_dotted_selection() {
    let p = Project::new(SIMPLE);
    p.write(
        "src/other_test.syl",
        r#"cell Top(clk: in Clock, a: in Bit) {
        assert(a, "other source")
    }"#,
    );
    let prove = |top| {
        p.command(&["prove", "--top", top, "--manifest", "syl.toml"])
            .env("PATH", p.0.path())
            .output()
            .unwrap()
    };
    let ambiguous = prove("Top");
    assert_eq!(ambiguous.status.code(), Some(1));
    let message = report(&ambiguous)["diagnostics"][0]["message"].to_string();
    for name in ["design_test.Top", "other_test.Top"] {
        assert!(message.contains(name), "{ambiguous:?}");
    }
    let selected = result(&prove("design_test.Top"), "missing_tool", false);
    assert_eq!(selected["assertions"], json!(["design_test.Top.assert[0]"]));
    let dir = selected["out_dir"].as_str().unwrap();
    let sv = p.read(&format!("{dir}/design.sv"));
    assert_eq!(
        sv.lines()
            .filter(|line| line.starts_with("module "))
            .count(),
        1
    );
}

#[path = "formal_test/hardware_test.rs"]
mod hardware_test;

#[test]
fn public_stream_example_replays_both_designs_and_preserves_a_completed_run() {
    let require_rtl = std::env::var_os("SYL_REQUIRE_RTL").is_some();
    if !tools_available() {
        assert!(!require_rtl, "formal tools missing for RTL replay");
        return;
    }
    if Command::new("python3").arg("--version").output().is_err() {
        assert!(
            !require_rtl && std::env::var_os("SYL_REQUIRE_FORMAL").is_none(),
            "python3 missing"
        );
        eprintln!("skipping the Stream example because python3 is missing");
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/formal/stream_test.py");
    let run = || {
        Command::new("python3")
            .current_dir(tmp.path())
            .arg(&script)
            .args(require_rtl.then_some("--require-rtl"))
            .args([
                "--sylc",
                env!("CARGO_BIN_EXE_sylc"),
                "--out-dir",
                "stream proof+1",
            ])
            .output()
            .unwrap()
    };
    let out = run();
    assert!(out.status.success(), "{out:?}");
    let root = tmp.path().join("stream proof+1");
    let summary = fs::read(root.join("result.json")).unwrap();
    let value: Value = serde_json::from_slice(&summary).unwrap();
    assert_eq!(value["schema_version"], 1);
    assert_eq!(value["status"], "passed");
    assert_eq!(value["proof"], "proved");
    assert_eq!(value["cover_cycle"], 4);
    assert_eq!(value["mutant_bmc"], "failed");
    assert_eq!(value["replay"], "reproduced");
    assert_eq!(value["mutant_sim"], "failed");
    assert_eq!(value["fixed_sim"], "passed");
    assert_ne!(value["stalled_payload"], value["overwrite_payload"]);
    assert_eq!(
        fs::read(root.join("regression.json")).unwrap(),
        fs::read(root.join("bmc/stimulus.json")).unwrap()
    );
    let rtl = &value["rtl"];
    let trace = &value["trace"];
    assert_eq!(trace["signal"], "CheckedSkid.down.payload");
    assert_eq!(trace["stale_source_rejected"], true);
    let digests = &trace["native"];
    for name in ["fixed", "fault"] {
        assert_eq!(digests[name]["status"], "verified");
    }
    assert_ne!(digests["fixed"]["sha256"], digests["fault"]["sha256"]);
    let aligned = &trace["rtl"];
    assert_eq!(aligned["status"], rtl["status"]);
    if rtl["status"] == "skipped" {
        assert!(!require_rtl);
        assert!(!root.join("rtl").exists());
    } else {
        assert_eq!(rtl["status"], "compared");
        assert_eq!(rtl["clock"], "Tb.CheckedSkid.clk");
        let diff = &rtl["first_difference"];
        assert_eq!(diff["cycle"], 3);
        assert_eq!(diff["phase"], "after");
        assert_eq!(diff["path"], "Tb.CheckedSkid.down_payload");
        assert_eq!(diff["fixed"], value["stalled_payload"]);
        assert_eq!(diff["fault"], value["overwrite_payload"]);
        assert_eq!(aligned["fixed_equal"], true);
        assert_eq!(aligned["stale_map_rejected"], true);
        assert_eq!(aligned["samples"], 4);
        let evidence = &trace["evidence"];
        assert_eq!(evidence["assertion"], value["failure"]["path"]);
        assert_eq!(evidence["assertion_cycle"], 4);
        assert_eq!(evidence["assertion_phase"], "rising_pre_update");
        assert_eq!(evidence["first_difference"]["phase"], "after_rising");
        assert_eq!(evidence["first_difference"]["cycle"], 3);
        assert_eq!(evidence["first_difference"]["native_value"], diff["fault"]);
        assert_eq!(evidence["first_difference"]["peer_value"], diff["fixed"]);
        for key in ["trace_overwrite", "trace_rtl_pair"] {
            let path = value["artifacts"][key].as_str().unwrap();
            let report: Value =
                serde_json::from_slice(&fs::read(root.join(path)).unwrap()).unwrap();
            assert_eq!(report["comparison"]["coverage"]["complete"], true);
            let mismatch = &report["mismatch"];
            assert_eq!(mismatch["path"], trace["signal"]);
            assert_eq!(mismatch["time"], "3");
            assert_eq!(mismatch["left_tick"], "7");
            assert_eq!(mismatch["right_tick"], "7");
            assert_eq!(mismatch["left"], diff["fixed"]);
            assert_eq!(mismatch["right"], diff["fault"]);
        }
        let rtl_report: Value =
            serde_json::from_slice(&fs::read(root.join("rtl/result.json")).unwrap()).unwrap();
        let stall = &rtl_report["history"][2];
        assert_eq!(stall["accepted"], true);
        assert_eq!(stall["transferred"], false);
        for name in ["fixed", "fault"] {
            assert!(root.join(format!("rtl/{name}.vcd")).is_file());
            assert_eq!(stall["after"][name]["down_payload"], diff[name]);
        }
    }
    assert!(!run().status.success(), "existing run must never be reused");
    assert_eq!(fs::read(root.join("result.json")).unwrap(), summary);
}

#[cfg(unix)]
#[path = "formal_test/engine_test.rs"]
mod engine_test;

#[path = "formal_test/instance_test.rs"]
mod instance_test;

#[path = "formal_test/properties_test.rs"]
mod properties_test;
