use super::{Command, Output, Project, Value, fs, json, report, result, tools_available};

// Saved from an actual SMTBMC/Yices run of stream_test.syl with the overwrite
// mutation in Project::stream. Replay must run on machines without the solver.
const CASE: &str = include_str!("counterexample_test.json");
const CASE_PATH: &str = "counterexample_test.json";

fn replay(p: &Project, variant: &str, args: &[&str]) -> Output {
    p.command(&[
        "replay",
        "--top",
        "CheckedSkid",
        "--manifest",
        "syl.toml",
        "--std-root",
        variant,
        "--witness",
        CASE_PATH,
    ])
    .args(args)
    .env("PATH", p.0.path())
    .output()
    .unwrap()
}

fn sim(p: &Project, variant: &str, stimulus: &str) -> Output {
    Command::new(env!("CARGO_BIN_EXE_sylc"))
        .current_dir(p.0.path())
        .args([
            "sim",
            "src/design_test.syl",
            "--top",
            "CheckedSkid",
            "--std-root",
            variant,
            "--stimulus",
            stimulus,
            "--diagnostics-format",
            "json",
        ])
        .output()
        .unwrap()
}

#[test]
fn standalone_witness_shrinks_to_first_native_failure_and_passes_on_correct_dut() {
    let p = Project::stream();
    p.write(CASE_PATH, CASE);
    let out = replay(
        &p,
        "fault",
        &["--stimulus-out", "prefix.json", "--vcd", "native.vcd"],
    );
    let r = result(&out, "reproduced", true);
    assert_eq!(r["witness_steps"], 5);
    assert_eq!(r["stimulus_steps"], 4);
    assert_eq!(r["failure"]["cycle"], 4);
    assert_eq!(r["failure"]["path"], "CheckedSkid.HoldOnStall_0.assert[1]");
    assert_eq!(r["sampled_ports"]["down_valid"], "1");
    assert_eq!(r["sampled_ports"]["down_ready"], "0");
    assert_eq!(r["sampled_ports"]["down_payload"], "00000000");
    let vcd = p.read("native.vcd");
    assert!(vcd.contains("$scope module CheckedSkid") && vcd.contains("#10\n"));
    let steps: Vec<Value> = serde_json::from_str(&p.read("prefix.json")).unwrap();
    assert_eq!(steps.len(), 4);
    assert_eq!(steps[0]["drive"]["rst"], "1");
    assert_eq!(steps[1]["drive"]["rst"], "0");
    assert_eq!(steps[1]["drive"]["up_payload"], "10000000");
    assert_eq!(steps[2]["drive"]["up_payload"], "00000000");
    for end in 0..steps.len() {
        p.write(
            "shorter.json",
            &serde_json::to_string(&steps[..end]).unwrap(),
        );
        let out = sim(&p, "fault", "shorter.json");
        assert!(out.status.success(), "{out:?}");
    }
    let fault = sim(&p, "fault", "prefix.json");
    assert_eq!(fault.status.code(), Some(1));
    let diagnostics = report(&fault);
    assert_eq!(diagnostics["diagnostics"][0]["code"], "E_SIM");
    assert_eq!(diagnostics["diagnostics"][0]["location"]["start_line"], 14);
    assert!(sim(&p, "golden", "prefix.json").status.success());
    let golden = replay(&p, "golden", &[]);
    result(&golden, "mismatch", false);
    assert_eq!(
        report(&golden)["diagnostics"][0]["code"],
        "E_REPLAY_MISMATCH"
    );
}

#[test]
fn replay_vcd_verifies_its_sources_and_matches_canonical_inspection_without_tools() {
    let p = Project::stream();
    p.write(CASE_PATH, CASE);
    result(
        &replay(&p, "fault", &["--vcd", "failure.vcd"]),
        "reproduced",
        true,
    );
    // The saved case uses a short top. Both canonical and short selections
    // must resolve to the same specialization without trusting the VCD alone.
    let run = |command: &str, source: &str, args: &[&str]| {
        p.command(&[command, "--manifest", "syl.toml", "--std-root", source])
            .args(args)
            .env("PATH", p.0.path())
            .output()
            .unwrap()
    };
    let mut digest = None;
    for top in ["CheckedSkid", "design_test.CheckedSkid"] {
        let signal = format!("{top}.down.payload");
        let selection = ["--top", top, "--signal", &signal];
        let args = [selection.as_slice(), &["--vcd", "failure.vcd", "--at", "7"]].concat();
        let trace = run("trace", "fault", &args);
        assert!(trace.status.success(), "{trace:?}");
        let trace: Value = serde_json::from_slice(&trace.stdout).unwrap();
        let provenance = &trace["vcd"]["provenance"];
        assert_eq!(provenance["status"], "verified");
        assert_eq!(provenance["schema_version"], 1);
        let sha = provenance["sha256"].as_str().unwrap().to_owned();
        assert_eq!(sha.len(), 64);
        assert_eq!(&sha, digest.get_or_insert(sha.clone()));
        let inspect = run("inspect", "fault", &selection);
        assert!(inspect.status.success(), "{inspect:?}");
        let inspect: Value = serde_json::from_slice(&inspect.stdout).unwrap();
        let linked = &trace["signals"][0];
        assert_eq!(linked["path"], signal);
        assert_eq!(linked["value"], "00000000");
        assert_eq!(linked["path"], inspect["selected"]);
        for key in ["uri", "range", "byte_start", "byte_end"] {
            assert!(!linked["source"][key].is_null());
            assert_eq!(linked["source"][key], inspect["signals"][0]["source"][key]);
        }
        let stale = run("trace", "golden", &args);
        assert_eq!(stale.status.code(), Some(1));
        assert_eq!(report(&stale)["diagnostics"][0]["code"], "E_TRACE_STALE");
        assert!(stale.stdout.is_empty());
    }
}

#[test]
fn wrong_assertion_cycle_message_or_source_is_never_a_success() {
    let p = Project::stream();
    for (field, changed) in [
        ("cycle", json!(5)),
        ("path", json!("CheckedSkid.HoldOnStall_0.assert[0]")),
        ("message", json!("different assertion")),
        ("module", json!("other.HoldOnStall")),
        ("byte_start", json!(0)),
        ("byte_end", json!(123)),
    ] {
        let mut case: Value = serde_json::from_str(CASE).unwrap();
        case["expected"][field] = changed;
        p.write(CASE_PATH, &case.to_string());
        let out = replay(
            &p,
            "fault",
            &[
                "--stimulus-out",
                "must_not_exist.json",
                "--vcd",
                "must_not_exist.vcd",
            ],
        );
        result(&out, "mismatch", false);
        let diagnostics = report(&out);
        assert_eq!(diagnostics["diagnostics"][0]["location"]["start_line"], 14);
        assert!(!p.0.path().join("must_not_exist.json").exists());
        assert!(!p.0.path().join("must_not_exist.vcd").exists());
    }
}

#[test]
fn rejects_malformed_or_unknown_input_including_rows_after_failure() {
    let p = Project::stream();
    let case: Value = serde_json::from_str(CASE).unwrap();
    let first = case["witness"]["steps"][0]["bits"].as_str().unwrap();
    for (path, replacement) in [
        ("/schema_version", json!(2)),
        ("/top", json!("Other")),
        ("/parameters", json!({"W": 8})),
        ("/environment/clock", json!("not_the_clock")),
        ("/environment/synchronous_reset/active_high", json!(false)),
        ("/environment/synchronous_reset/cycles", json!(0)),
        ("/witness/format", json!("something else")),
        ("/witness/generator", json!("unknown")),
        ("/witness/clocks", json!([])),
        ("/witness/clocks/0/edge", json!("negedge")),
        ("/witness/clocks/0/path", json!(["\\other"])),
        ("/witness/signals/1/path", json!(["\\up_valid"])),
        ("/witness/signals/1/path", json!(["\\dut", "\\internal"])),
        ("/witness/signals/2/offset", json!(1)),
        ("/witness/signals/2/width", json!(64)),
        ("/witness/signals/3/init_only", json!(true)),
        ("/witness/signals/4/init_only", json!(false)),
        ("/witness/steps", json!([])),
        ("/witness/steps/0/bits", json!("00")),
        ("/witness/steps/0/bits", json!(format!("?{}", &first[1..]))),
        ("/witness/steps/1/bits", json!("x1000000000")),
        ("/witness/steps/2/bits", json!("100000000001")),
        ("/witness/steps/4/bits", json!("0000000000?")),
    ] {
        let mut case: Value = serde_json::from_str(CASE).unwrap();
        *case.pointer_mut(path).unwrap() = replacement;
        p.write(CASE_PATH, &case.to_string());
        let out = replay(&p, "fault", &[]);
        result(&out, "invalid", false);
        assert_eq!(
            report(&out)["diagnostics"][0]["code"],
            "E_REPLAY_INPUT",
            "{path}"
        );
    }
}

#[test]
fn validates_the_harness_assumption_against_native_ready() {
    let p = Project::stream();
    let src = p
        .read("fault/skid.syl")
        .replace("up.ready := not full", "up.ready := 0");
    p.write("fault/skid.syl", &src);
    p.write(CASE_PATH, CASE);
    let out = replay(&p, "fault", &[]);
    let r = result(&out, "mismatch", false);
    assert!(
        r["message"]
            .as_str()
            .unwrap()
            .contains("cycle 3 violates the up hold assumption")
    );
}

#[test]
fn output_preflight_protects_witness_source_manifest_and_both_outputs() {
    let p = Project::stream();
    p.write(CASE_PATH, CASE);
    p.write("saved.json", "keep");
    // An image used by a different top remains a protected project input.
    p.write(
        "src/rom_test.syl",
        r#"cell Rom(clk: in Clock, addr: in UInt<1>) -> data: UInt<8> {
        @mem_init_file("image.hex") mem words: [2] UInt<8>
        data := words[addr]
    }"#,
    );
    p.write("image.hex", "01\n02\n");
    let root = p.0.path();
    fs::hard_link(root.join("image.hex"), root.join("rom.vcd")).unwrap();
    fs::hard_link(root.join(CASE_PATH), root.join("alias.vcd")).unwrap();
    let imported = p.read("fault/skid.syl");
    fs::hard_link(root.join("fault/skid.syl"), root.join("imported.vcd")).unwrap();
    fs::hard_link(root.join("saved.json"), root.join("same-output.vcd")).unwrap();
    for vcd in [
        "rom.vcd",
        "alias.vcd",
        "imported.vcd",
        "same-output.vcd",
        CASE_PATH,
        "syl.toml",
        "src/design_test.syl",
        "saved.json",
    ] {
        let out = replay(&p, "fault", &["--stimulus-out", "saved.json", "--vcd", vcd]);
        result(&out, "error", false);
        assert_eq!(report(&out)["diagnostics"][0]["code"], "E_CLI");
        assert_eq!(p.read(CASE_PATH), CASE);
        assert_eq!(p.read("saved.json"), "keep");
        assert_eq!(p.read("image.hex"), "01\n02\n");
        assert_eq!(p.read("fault/skid.syl"), imported);
        assert_eq!(
            p.read("src/design_test.syl"),
            include_str!("stream_test.syl")
        );
    }
}

#[test]
fn real_solver_tracks_active_low_reset_width_parameters_and_canonical_top() {
    if !tools_available() {
        return;
    }
    let p = Project::new(
        r#"
        cell Low<W: nat>(c: in Clock, rst_n: in Reset<Sync, ActiveLow>, value: in UInt<W>) {
            reg held: UInt<W> reset(rst_n, 0)
            next held := value
            assert(value eq held, "changed {value:#x}")
        }
    "#,
    );
    let out = p.run(&[
        "prove",
        "--top",
        "design_test.Low",
        "--depth",
        "4",
        "--reset-cycles",
        "2",
        "--param",
        "W=73",
        "--out-dir",
        "checked",
    ]);
    let check = result(&out, "failed", false);
    assert_eq!(check["native_replay"]["status"], "reproduced", "{check}");
    assert_eq!(check["native_replay"]["failure"]["cycle"], 3);
    let out = p.run(&[
        "replay",
        "--top",
        "design_test.Low",
        "--param",
        "W=73",
        "--witness",
        "checked/counterexample.json",
        "--stimulus-out",
        "replayed.json",
        "--vcd",
        "specialized.vcd",
    ]);
    result(&out, "reproduced", true);
    assert_eq!(p.read("replayed.json"), p.read("checked/stimulus.json"));
    let steps: Vec<Value> = serde_json::from_str(&p.read("replayed.json")).unwrap();
    assert_eq!(steps[0]["drive"]["rst_n"], "0");
    assert_eq!(steps[1]["drive"]["rst_n"], "0");
    assert_eq!(steps[2]["drive"]["rst_n"], "1");
    assert_eq!(steps[2]["drive"]["value"].as_str().unwrap().len(), 73);
    let trace = |width: &str| {
        p.run(&[
            "trace",
            "--vcd",
            "specialized.vcd",
            "--top",
            "Low",
            "--param",
            width,
            "--signal",
            "Low.value",
        ])
    };
    let verified = trace("W=73");
    assert!(verified.status.success(), "{verified:?}");
    let linked: Value = serde_json::from_slice(&verified.stdout).unwrap();
    assert_eq!(linked["vcd"]["provenance"]["status"], "verified");
    assert_eq!(linked["signals"][0]["width"], 73);
    let stale = trace("W=72");
    assert_eq!(stale.status.code(), Some(1));
    assert_eq!(report(&stale)["diagnostics"][0]["code"], "E_TRACE_STALE");
    assert!(stale.stdout.is_empty());
}

#[test]
fn real_solver_distinguishes_sibling_assertions_and_ignores_induction_traces() {
    if !tools_available() {
        return;
    }
    let p = Project::new(
        r#"
        cell Check(c:in Clock, x:in Bit){ assert(x, "x must hold") }
        cell Pair(c:in Clock, a:in Bit){
            place Check(c:c, x:1)
            place Check(c:c, x:a)
        }
    "#,
    );
    let out = p.run(&["prove", "--top", "Pair", "--depth", "3"]);
    let check = result(&out, "failed", false);
    assert_eq!(check["native_replay"]["status"], "reproduced", "{check}");
    assert_eq!(check["native_replay"]["failure"]["cycle"], 1);
    assert_eq!(
        check["native_replay"]["failure"]["path"],
        "Pair.Check_1.assert[1]"
    );
}

#[test]
fn real_cover_trace_with_an_assertion_failure_never_counts_as_covered() {
    if !tools_available() {
        return;
    }
    for (condition, cycle) in [("not q", 3), ("q", 2)] {
        let source = format!(
            r#"
            cell Top(clk:in Clock, rst:in Reset, a:in Bit) -> y:Bit {{
                reg q: Bit reset(rst, 0)
                next q := a
                y := q
                assert({condition}, "bad")
            }}
        "#
        );
        let p = Project::new(&source);
        let out = p.run(&[
            "cover",
            "--top",
            "Top",
            "--goal",
            "y",
            "--depth",
            "3",
            "--out-dir",
            "checked",
        ]);
        let check = result(&out, "failed", false);
        assert_eq!(report(&out)["diagnostics"][0]["code"], "E_FORMAL_ASSERTION");
        assert_eq!(check["cover_cycle"], 3);
        assert_eq!(check["solver_witness"], "run/engine_0/trace0.yw");
        assert_eq!(check["native_replay"]["failure"]["cycle"], cycle, "{check}");
        let out = p.run(&[
            "replay",
            "--top",
            "Top",
            "--witness",
            "checked/counterexample.json",
        ]);
        assert_eq!(result(&out, "reproduced", true)["stimulus_steps"], cycle);
    }
}

#[test]
fn real_arbitrary_initial_state_is_not_forced_into_the_native_simulator() {
    if !tools_available() {
        return;
    }
    let p = Project::new(
        r#"
        cell Unknown(c:in Clock) {
            reg cold: Bit
            next cold := 1
            assert(cold, "cold start")
        }
    "#,
    );
    let out = p.run(&[
        "prove",
        "--top",
        "Unknown",
        "--depth",
        "3",
        "--out-dir",
        "checked",
    ]);
    let check = result(&out, "failed", false);
    assert_eq!(check["native_replay"]["status"], "unavailable", "{check}");
    assert!(
        check["native_replay"]["message"]
            .as_str()
            .unwrap()
            .contains("four-state")
    );
    assert!(!p.0.path().join("checked/counterexample.json").exists());
}

#[test]
fn requires_named_objects_and_unique_parameter_keys_in_the_replay_schema() {
    let p = Project::stream();
    let reject_positional = || {
        let out = replay(&p, "fault", &[]);
        let data = result(&out, "invalid", false);
        let diagnostic = &report(&out)["diagnostics"][0];
        assert_eq!(diagnostic["code"], "E_REPLAY_INPUT");
        assert_eq!(diagnostic["message"], data["message"]);
        assert!(
            data["message"]
                .as_str()
                .unwrap()
                .contains("expected a JSON object")
        );
    };
    let mut case: Value = serde_json::from_str(CASE).unwrap();
    let positional = json!([
        case["schema_version"],
        case["top"],
        case["parameters"],
        case["environment"],
        case["expected"],
        case["witness"]
    ]);
    p.write(CASE_PATH, &positional.to_string());
    reject_positional();

    for (pointer, fields) in [
        (
            "/environment",
            &[
                "clock",
                "synchronous_reset",
                "hold_valid_and_payload_after_stall",
            ][..],
        ),
        (
            "/environment/synchronous_reset",
            &["port", "active_high", "cycles"],
        ),
        (
            "/expected",
            &[
                "cycle",
                "path",
                "message",
                "module",
                "byte_start",
                "byte_end",
            ],
        ),
        (
            "/witness",
            &["format", "generator", "clocks", "signals", "steps"],
        ),
        ("/witness/clocks/0", &["path", "edge", "offset"]),
        (
            "/witness/signals/0",
            &["path", "width", "offset", "init_only"],
        ),
        ("/witness/steps/0", &["bits"]),
    ] {
        let slot = case.pointer_mut(pointer).unwrap();
        let original = slot.clone();
        *slot = Value::Array(
            fields
                .iter()
                .map(|field| original[*field].clone())
                .collect(),
        );
        p.write(CASE_PATH, &case.to_string());
        reject_positional();
        *case.pointer_mut(pointer).unwrap() = original;
    }

    p.write(
        CASE_PATH,
        &CASE.replace("\"parameters\": {}", "\"parameters\": {\"W\": 4, \"W\": 3}"),
    );
    let r = result(&replay(&p, "fault", &[]), "invalid", false);
    assert!(
        r["message"]
            .as_str()
            .unwrap()
            .contains("duplicate parameter")
    );
}

#[test]
fn real_solver_uses_generated_scope_to_distinguish_one_repeated_placement() {
    if !tools_available() {
        return;
    }
    let p = Project::new(
        r#"
        cell Element(c: in Clock, x: in Bit) { assert(x, "expected one") }
        cell Generated<N: nat>(c: in Clock) {
            signal values: UInt<N> := 3
            let checks = for i in 0..N { place Element(c: c, x: values[i]) }
        }
    "#,
    );
    let out = p.run(&[
        "prove",
        "--top",
        "Generated",
        "--param",
        "N=3",
        "--bmc",
        "--depth",
        "3",
        "--out-dir",
        "checked",
    ]);
    let check = result(&out, "failed", false);
    assert_eq!(
        check["native_replay"]["failure"]["path"], "Generated.checks[2].assert[2]",
        "{check}"
    );
    let out = p.run(&[
        "replay",
        "--top",
        "Generated",
        "--param",
        "N=3",
        "--witness",
        "checked/counterexample.json",
    ]);
    assert_eq!(result(&out, "reproduced", true)["failure"]["cycle"], 1);
}

#[test]
fn solver_internal_undefined_choices_are_never_driven_into_native_state() {
    let p = Project::stream();
    let mut case: Value = serde_json::from_str(CASE).unwrap();
    case["witness"]["signals"].as_array_mut().unwrap().insert(
        0,
        json!({
            "path": ["\\_witness_", "\\anyseq_auto_setundef_cc_550_execute_672"],
            "width": 3, "offset": 0, "init_only": false
        }),
    );
    for row in case["witness"]["steps"].as_array_mut().unwrap() {
        row["bits"] = format!("{}101", row["bits"].as_str().unwrap()).into();
    }
    p.write(CASE_PATH, &case.to_string());
    let out = replay(&p, "fault", &["--stimulus-out", "prefix.json"]);
    assert_eq!(
        result(&out, "reproduced", true)["ignored_symbolic_drivers"],
        1
    );
    assert!(!p.read("prefix.json").contains("anyseq"));
    result(&replay(&p, "golden", &[]), "mismatch", false);
    case["witness"]["signals"][0]["path"][1] = "\\arbitrary_override".into();
    p.write(CASE_PATH, &case.to_string());
    result(&replay(&p, "fault", &[]), "invalid", false);
}

#[test]
fn replay_cannot_replace_dependency_locks_manifests_or_unused_ip() {
    let p = Project::stream();
    p.write(CASE_PATH, CASE);
    p.write(
        "syl.toml",
        "schema_version=1\n[paths]\nworkspace_roots=['src']\n[dependencies]\nchip={path='vendor/chip'}\n",
    );
    p.write(
        "vendor/chip/syl.toml",
        "schema_version=1\n[project]\nname='chip'\nversion='1.0.0'\n[ip]\nfiles=['device.sv']\n",
    );
    p.write("vendor/chip/device.sv", "module Device; endmodule\n");
    p.write("saved.json", "keep");
    let update = p.run(&["deps", "update", "--offline"]);
    assert!(update.status.success(), "{update:?}");
    let root = p.0.path();
    let alias = root.join("alias.vcd");
    for path in ["syl.lock", "vendor/chip/syl.toml", "vendor/chip/device.sv"] {
        let original = p.read(path);
        fs::hard_link(root.join(path), &alias).unwrap();
        let out = replay(
            &p,
            "fault",
            &["--stimulus-out", "saved.json", "--vcd", "alias.vcd"],
        );
        result(&out, "error", false);
        assert_eq!(report(&out)["diagnostics"][0]["code"], "E_CLI");
        assert_eq!(p.read(path), original);
        assert_eq!(p.read("saved.json"), "keep");
        fs::remove_file(&alias).unwrap();
    }
}
