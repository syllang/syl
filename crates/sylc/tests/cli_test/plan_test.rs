use super::*;

const FAULT: &str = include_str!("../../../../examples/verification/backpressure_test.syl");
const FAULT_PLAN: &str = include_str!("../../../../examples/verification/backpressure_test.json");

fn results(output: &Output) -> Value {
    serde_json::from_slice(&output.stdout).unwrap_or_else(|_| {
        panic!(
            "stdout={} stderr={}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )
    })
}

fn test(p: &TestProject, args: &[&str]) -> Output {
    let mut command = vec![
        "test",
        "top.syl",
        "--plan",
        "plan.json",
        "--json",
        "--diagnostics-format",
        "json",
    ];
    command.extend_from_slice(args);
    p.run("", &command)
}

#[test]
fn project_discovery_logs_and_four_state_drives_replay_from_nested_cwd() {
    let p = TestProject::new();
    p.write("syl.toml", "[paths]\nworkspace_roots = ['src']\n");
    p.write(
        "src/top.syl",
        r#"cell Pipeline<W:nat=4,>(clk:in Clock,rst:in Reset,i:in UInt<W>)->y:UInt<W> {
        reg q:UInt<W> reset(rst,0)
        next q:=i
        y:=q
        log("sample {i:b}")
    }"#,
    );
    let doc = json!({
        "schema_version":1,"top":"Pipeline","params":{"W":8},
        "clocks":{"clk":{"period":1}},"resets":{"rst":{"ticks":1}},
        "steps":[{"drive":{"i":0},"expect":{"y":0}},
                 {"drive":{"i":"01xz10zx"},"expect":{"y":"01xz10zx"}},
                 {"drive":{"i":5},"expect":{"y":5}}]
    });
    p.write("plan.json", &doc.to_string());
    let vcd = p.write("old.vcd", "previous failure");
    let out = p.run(
        "src",
        &[
            "test",
            "--plan",
            "../plan.json",
            "--seed",
            "77",
            "--replay",
            "../steps.json",
            "--failure-vcd",
            "../old.vcd",
            "--json",
            "--diagnostics-format",
            "json",
        ],
    );
    success(&out);
    assert_eq!(report(&out)["diagnostics"], json!([]));
    let data = results(&out);
    assert_eq!(data["schema_version"], 1);
    assert_eq!(data["status"], "PASS");
    assert_eq!(data["top"], "Pipeline");
    assert_eq!(data["params"], json!({"W":8}));
    assert_eq!(data["seed"], 77);
    assert_eq!(data["logs"].as_array().unwrap().len(), 2);
    assert_eq!(data["replay"]["kind"], "pass");
    let trace: Value = serde_json::from_slice(&fs::read(p.0.join("steps.json")).unwrap()).unwrap();
    assert_eq!(trace[1]["drive"]["i"], "01xz10zx");
    assert_eq!(trace[1]["expect"]["y"], "01xz10zx");
    assert_eq!(fs::read_to_string(vcd).unwrap(), "previous failure");
    let sim = p.run(
        "",
        &[
            "sim",
            "src/top.syl",
            "--top",
            "Pipeline",
            "--param",
            "W=8",
            "--stimulus",
            "steps.json",
        ],
    );
    success(&sim);
    assert!(String::from_utf8_lossy(&sim.stdout).contains("y=00000101"));
}

#[test]
fn seeded_assertion_reduces_to_four_steps_and_matches_the_native_source_diagnostic() {
    let p = TestProject::new();
    p.write("top.syl", FAULT);
    p.write("plan.json", FAULT_PLAN);
    let args = [
        "--minimize",
        "--replay",
        "reduced.json",
        "--failure-vcd",
        "failure.vcd",
    ];
    let out = test(&p, &args);
    assert_eq!(out.status.code(), Some(1));
    let result = results(&out);
    assert_eq!(result["status"], "FAIL");
    assert_eq!(result["failure"]["code"], "E_TEST_ASSERT");
    assert_eq!(result["failure"]["phase"], "rising");
    assert_eq!(result["failure"]["tick"], 18);
    assert_eq!(result["replay"]["kind"], "assertion");
    assert_eq!(result["replay"]["original_steps"], 19);
    assert_eq!(result["replay"]["steps"], 4);
    assert_eq!(result["replay"]["cycle"], 4);
    assert_eq!(result["failure"]["cycle"], 19);
    let diag = &report(&out)["diagnostics"][0];
    assert_eq!(diag["code"], "E_TEST_ASSERT");
    assert_eq!(diag["location"]["file"], "top.syl");
    let replay = fs::read(p.0.join("reduced.json")).unwrap();
    let vcd = fs::read_to_string(p.0.join("failure.vcd")).unwrap();
    assert!(vcd.contains("$scope module BackpressureProbe"));
    assert!(vcd.contains("#10\n1s0"));
    let again = test(&p, &args);
    assert_eq!(out.stdout, again.stdout);
    assert_eq!(out.stderr, again.stderr);
    assert_eq!(replay, fs::read(p.0.join("reduced.json")).unwrap());
    let sim = p.run(
        "",
        &[
            "sim",
            "top.syl",
            "--top",
            "BackpressureProbe",
            "--param",
            "INJECT=true",
            "--stimulus",
            "reduced.json",
            "--diagnostics-format",
            "json",
        ],
    );
    assert_eq!(sim.status.code(), Some(1));
    let sim_diag = &report(&sim)["diagnostics"][0];
    assert_eq!(sim_diag["location"], diag["location"]);
    let message = sim_diag["message"].as_str().unwrap();
    assert!(message.contains("cycle 4") && message.contains("payload changed under backpressure"));
    let mut fixed: Value = serde_json::from_str(FAULT_PLAN).unwrap();
    fixed["params"]["INJECT"] = json!(false);
    p.write("plan.json", &fixed.to_string());
    let out = test(&p, &["--seed", "123"]);
    success(&out);
    assert_eq!(results(&out)["ticks"], 216);
    assert_eq!(results(&out)["seed"], 123);
}

#[test]
fn standard_skid_example_checks_order_and_replays_pre_edge_observations() {
    let p = TestProject::new();
    p.write(
        "library/stream.syl",
        include_str!("../../../../examples/std/stream.syl"),
    );
    p.write("top.syl", include_str!("../../../../examples/std/skid.syl"));
    let plan = include_str!("../../../../examples/verification/skid_test.json");
    p.write("plan.json", plan);
    let args = ["--std-root", "library", "--replay", "steps.json"];
    let out = test(&p, &args);
    success(&out);
    let data = results(&out);
    assert_eq!(data["scoreboards"]["received"]["matched"], 2);
    assert_eq!(data["coverage"]["stall"]["hits"], 2);
    assert_eq!(data["monitors"]["full_head"], 1);
    let sim = || {
        p.run(
            "",
            &[
                "sim",
                "top.syl",
                "--std-root",
                "library",
                "--top",
                "SkidBuffer",
                "--param",
                "T_WIDTH=8",
                "--stimulus",
                "steps.json",
                "--diagnostics-format",
                "json",
            ],
        )
    };
    success(&sim());
    let mut doc: Value = serde_json::from_str(plan).unwrap();
    doc["scoreboards"]["received"]["expected"][0] = json!(34);
    p.write("plan.json", &doc.to_string());
    let out = test(&p, &args);
    assert_eq!(out.status.code(), Some(1));
    let data = results(&out);
    assert_eq!(data["failure"]["code"], "E_TEST_SCOREBOARD");
    assert_eq!(data["failure"]["phase"], "pre");
    assert_eq!(data["failure"]["transaction"], 0);
    assert_eq!(data["failure"]["expected"], "00100010");
    assert_eq!(data["failure"]["observed"], "00010001");
    assert_eq!(data["replay"]["kind"], "mismatch");
    let out = sim();
    assert_eq!(out.status.code(), Some(1));
    assert!(
        report(&out)["diagnostics"][0]["message"]
            .as_str()
            .unwrap()
            .contains("expected 00100010, observed 00010001")
    );
}

#[test]
fn plan_only_timeout_is_explicit_in_human_and_json_reports() {
    let p = TestProject::new();
    p.write(
        "top.syl",
        "cell Top(clk:in Clock,valid:in Bit)->ready:Bit { ready:=0 }",
    );
    p.write("plan.json",&json!({
        "schema_version":1,"top":"Top","clocks":{"clk":{"period":1}},
        "steps":[{"drive":{"valid":1},"handshake":{"clock":"clk","valid":"valid","ready":"ready","timeout":3}}]
    }).to_string());
    let args = ["--replay", "timeout.json", "--minimize"];
    let out = test(&p, &args);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(results(&out)["replay"]["kind"], "plan_only");
    assert_eq!(results(&out)["ticks"], 3);
    assert_eq!(report(&out)["diagnostics"][0]["code"], "E_TEST_TIMEOUT");
    let human = p.run(
        "",
        &[
            "test",
            "top.syl",
            "--plan",
            "plan.json",
            "--replay",
            "timeout.json",
        ],
    );
    assert!(String::from_utf8_lossy(&human.stdout).contains("Rerun --plan with --seed 0"));
    success(&p.run(
        "",
        &[
            "sim",
            "top.syl",
            "--top",
            "Top",
            "--stimulus",
            "timeout.json",
        ],
    ));
}

#[test]
fn invalid_plan_data_and_legacy_option_conflicts_are_actionable() {
    let p = TestProject::new();
    p.write("top.syl", CLEAN);
    for (doc, needle) in [
        (
            r#"{"schema_version":1,"top":"Top","steps":[{"drive":{"a":1,"a":0}}]}"#,
            "duplicate name",
        ),
        (
            r#"{"schema_version":1,"top":"Top","steps":[{"drive":{"a":1}}]}"#,
            "no DUT checks",
        ),
        (
            r#"{"schema_version":1,"top":"Top","steps":[{"drive":{"a":2},"expect":{"y":1}}]}"#,
            "steps[0].drive.a",
        ),
        (
            r#"{"schema_version":1,"top":"Top","steps":[{"drive":{"a":1},"expect":{"y":2}}]}"#,
            "steps[0].expect.y",
        ),
    ] {
        p.write("plan.json", doc);
        let out = test(&p, &["--replay", "never.json"]);
        failure(&out);
        let diag = &report(&out)["diagnostics"][0];
        assert_eq!(diag["code"], "E_TEST_PLAN");
        assert!(diag["message"].as_str().unwrap().contains(needle), "{diag}");
        assert!(!p.0.join("never.json").exists());
    }
    for args in [
        &["--plan", "plan.json", "--cycles", "3"][..],
        &["--reset-cycles", "1", "--plan", "plan.json"],
        &["--filter", "T", "--plan", "plan.json"],
        &["--plan", "plan.json", "--minimize"],
        &["--seed", "3"],
        &["--replay", "oops.json"],
        &["--case-out", "oops.json"],
        &["--failure-vcd", "oops.vcd"],
    ] {
        let out = p.run("", &[&["test", "top.syl"][..], args].concat());
        assert_eq!(out.status.code(), Some(2), "{args:?}");
    }
}

#[test]
fn preflight_protects_the_plan_sources_manifest_and_sibling_output_aliases() {
    let p = TestProject::new();
    let src = p.write("top.syl", FAULT);
    let manifest = p.write("syl.toml", "");
    let plan = p.write("plan.json", FAULT_PLAN);
    let saved = p.write("saved.json", "keep me");
    fs::hard_link(&plan, p.0.join("plan.alias")).unwrap();
    fs::hard_link(&src, p.0.join("source.alias")).unwrap();
    fs::hard_link(&manifest, p.0.join("manifest.alias")).unwrap();
    fs::hard_link(&saved, p.0.join("saved.alias")).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&plan, p.0.join("plan.link")).unwrap();
    for vcd in [
        "plan.json",
        "plan.alias",
        "source.alias",
        "manifest.alias",
        "saved.json",
        "saved.alias",
        #[cfg(unix)]
        "plan.link",
    ] {
        let out = test(&p, &["--replay", "saved.json", "--failure-vcd", vcd]);
        failure(&out);
        assert_eq!(report(&out)["diagnostics"][0]["code"], "E_CLI", "{vcd}");
        assert_eq!(fs::read_to_string(&saved).unwrap(), "keep me");
    }
    failure(&test(&p, &["--replay", "source.alias"]));
    assert_eq!(fs::read_to_string(&plan).unwrap(), FAULT_PLAN);
    assert_eq!(fs::read_to_string(&src).unwrap(), FAULT);
    assert_eq!(fs::read_to_string(&manifest).unwrap(), "");
}

#[cfg(target_os = "linux")]
#[test]
fn failed_stdout_still_leaves_valid_machine_diagnostics() {
    let p = TestProject::new();
    p.write("top.syl", CLEAN);
    p.write(
        "plan.json",
        r#"{"schema_version":1,"top":"Top","steps":[{"drive":{"a":1},"expect":{"y":1}}]}"#,
    );
    let out = Command::new(env!("CARGO_BIN_EXE_sylc"))
        .current_dir(&p.0)
        .args([
            "test",
            "top.syl",
            "--plan",
            "plan.json",
            "--json",
            "--diagnostics-format",
            "json",
        ])
        .stdout(fs::File::options().write(true).open("/dev/full").unwrap())
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(report(&out)["diagnostics"][0]["code"], "E_IO");
}

#[test]
fn passing_tests_protect_conditional_paths_even_when_the_waveform_is_skipped() {
    let project = TestProject::new();
    project.write("top.syl", CLEAN);
    let plan = project.write(
        "plan.json",
        r#"{"schema_version":1,"top":"Top","steps":[{"drive":{"a":1},"expect":{"y":1}}]}"#,
    );
    let old = project.write("old.json", "old");
    fs::hard_link(&old, project.0.join("old.alias")).unwrap();
    fs::hard_link(&plan, project.0.join("plan.alias")).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink("new.json", project.0.join("dangling.vcd")).unwrap();
    for args in [
        &["--failure-vcd", "plan.alias"][..],
        &["--replay", "old.json", "--failure-vcd", "old.alias"],
        &["--replay", "new.json", "--failure-vcd", "./new.json"],
        #[cfg(unix)]
        &["--replay", "new.json", "--failure-vcd", "dangling.vcd"],
    ] {
        let out = test(&project, args);
        failure(&out);
        assert_eq!(report(&out)["diagnostics"][0]["code"], "E_CLI");
        assert!(out.stdout.is_empty());
        assert_eq!(fs::read_to_string(&old).unwrap(), "old");
        assert!(!project.0.join("new.json").exists());
    }
    success(&test(&project, &["--failure-vcd", "new.vcd"]));
    assert!(!project.0.join("new.vcd").exists());
}

#[test]
fn explicit_manifest_input_and_invalid_plan_errors_precede_output_validation() {
    let project = TestProject::new();
    project.write(
        "design/syl.toml",
        "[paths]\nworkspace_roots = ['src']\nopaque_summaries = ['summary.json']\n",
    );
    let summary = project.write(
        "design/summary.json",
        r#"{"schema_version":1,"summaries":[]}"#,
    );
    fs::hard_link(&summary, project.0.join("alias.json")).unwrap();
    project.write("design/src/top.syl", CLEAN);
    let command = |trace| {
        project.run(
            "",
            &[
                "--manifest",
                "design/syl.toml",
                "test",
                "--plan",
                "plan.json",
                "--replay",
                trace,
                "--json",
                "--diagnostics-format=json",
            ],
        )
    };
    let out = command("alias.json");
    failure(&out);
    assert_eq!(report(&out)["diagnostics"][0]["code"], "E_IO");
    project.write("plan.json", "{\n \"schema_version\": 1,");
    let out = command("alias.json");
    failure(&out);
    let diagnostic = &report(&out)["diagnostics"][0];
    assert_eq!(diagnostic["code"], "E_TEST_PLAN");
    let message = diagnostic["message"].as_str().unwrap();
    assert!(
        message.contains("plan.json") && message.contains("line 2"),
        "{diagnostic}"
    );
    assert!(out.stdout.is_empty());
    project.write(
        "plan.json",
        r#"{"schema_version":1,"top":"Top","steps":[{"drive":{"a":1},"expect":{"y":1}}]}"#,
    );
    let out = command("alias.json");
    failure(&out);
    assert_eq!(report(&out)["diagnostics"][0]["code"], "E_CLI");
    assert_eq!(
        fs::read_to_string(&summary).unwrap(),
        r#"{"schema_version":1,"summaries":[]}"#
    );
    success(&command("steps.json"));
    assert!(project.0.join("steps.json").exists());
    assert!(!project.0.join("design/steps.json").exists());
}

#[test]
fn neither_success_nor_failure_can_overwrite_declared_memory_images() {
    let p = TestProject::new();
    p.write(
        "top.syl",
        r#"cell Top(clk:in Clock, addr:in UInt<1>)->y:UInt<8>{
            @mem_init_file("fw.hex") mem words:[2] UInt<8>
            y:=mem_read_comb(words,addr)
        }
        cell Unselected(clk:in Clock)->q:UInt<8>{
            @mem_init_file("other.hex") mem words:[2] UInt<8>
            q:=mem_read_comb(words,0)
        }"#,
    );
    let contents = "00\n01\n";
    let firmware = p.write("fw.hex", contents);
    let other = p.write("other.hex", contents);
    let saved = p.write("previous.json", "keep");
    fs::hard_link(&firmware, p.0.join("image.alias")).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&firmware, p.0.join("image.link")).unwrap();
    for expected in [1, 0] {
        let doc = json!({
            "schema_version":1, "top":"Top", "clocks":{"clk":{"period":1}},
            "steps":[{"drive":{"addr":1},"expect":{"y":expected}}]
        });
        p.write("plan.json", &doc.to_string());
        let control = test(&p, &[]);
        assert_eq!(
            results(&control)["status"],
            if expected == 1 { "PASS" } else { "FAIL" }
        );
        for path in [
            "fw.hex",
            "other.hex",
            "image.alias",
            #[cfg(unix)]
            "image.link",
        ] {
            for args in [
                &["--replay", path][..],
                &["--case-out", path],
                &["--replay", "previous.json", "--failure-vcd", path],
            ] {
                let out = test(&p, args);
                failure(&out);
                assert_eq!(report(&out)["diagnostics"][0]["code"], "E_CLI");
                assert_eq!(fs::read_to_string(&firmware).unwrap(), contents);
                assert_eq!(fs::read_to_string(&other).unwrap(), contents);
                assert_eq!(fs::read_to_string(&saved).unwrap(), "keep");
            }
        }
    }
}

#[test]
fn reduced_failure_waveform_verifies_the_source_and_specialization() {
    let p = TestProject::new();
    p.write("top.syl", FAULT);
    p.write("plan.json", FAULT_PLAN);
    let out = test(
        &p,
        &[
            "--replay",
            "steps.json",
            "--minimize",
            "--failure-vcd",
            "failed.vcd",
        ],
    );
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(report(&out)["diagnostics"][0]["code"], "E_TEST_ASSERT");
    assert_eq!(results(&out)["replay"]["cycle"], 4);
    let trace = |param| {
        p.run(
            "",
            &[
                "trace",
                "top.syl",
                "--top",
                "BackpressureProbe",
                "--param",
                param,
                "--vcd",
                "failed.vcd",
                "--signal",
                "BackpressureProbe.payload",
                "--json",
                "--diagnostics-format=json",
            ],
        )
    };
    let out = trace("INJECT=true");
    success(&out);
    let data = results(&out);
    assert_eq!(data["vcd"]["provenance"]["status"], "verified");
    assert_eq!(data["vcd"]["provenance"]["schema_version"], 1);
    let signal = &data["signals"][0];
    assert_eq!(signal["path"], "BackpressureProbe.payload");
    assert!(
        signal["source"]["uri"]
            .as_str()
            .unwrap()
            .ends_with("/top.syl")
    );
    let check_stale = |out: Output| {
        failure(&out);
        assert_eq!(report(&out)["diagnostics"][0]["code"], "E_TRACE_STALE");
    };
    check_stale(trace("INJECT=false"));
    p.write("top.syl", &format!("// moved source location\n{FAULT}"));
    check_stale(trace("INJECT=true"));
}

#[test]
fn plan_specialization_handles_finite_recursion_and_reports_depth_overflow() {
    let p = TestProject::new();
    p.write(
        "top.syl",
        r#"cell Link<N: nat = 2,>(x: in Bit, y: out Bit) {
            if N > 1 {
                const REST: nat = N - 1
                let next_link = place Link<REST>(x: x, y: y)
            } else {
                y := x
            }
        }"#,
    );
    let run = |n| {
        p.write(
            "plan.json",
            &json!({
                "schema_version": 1, "top": "Link", "params": {"N": n},
                "steps": [{"drive": {"x": 1}, "expect": {"y": 1}}]
            })
            .to_string(),
        );
        test(&p, &["--no-std"])
    };
    for depth in [256, 512] {
        let out = run(depth);
        success(&out);
        assert_eq!(results(&out)["status"], "PASS");
    }

    let out = run(513);
    failure(&out);
    let error = &report(&out)["diagnostics"][0];
    assert_eq!(error["code"], "E_SIM");
    assert!(
        error["message"]
            .as_str()
            .unwrap()
            .contains("instance depth")
    );
}

const READ: &str = "cell Leaf<K:nat=3>(q:in [pow2(K)]Bit, d:out Bit) { d := q[7] }
cell Top<N:nat=2, M:nat=N+1>(q:in [pow2(M)]Bit, d:out Bit) {
    place Leaf<M>(q:q, d:d)
}";

#[test]
fn plan_instance_errors_match_check_and_sim_before_writing_any_case() {
    const WRITE: &str = "cell Leaf<K:nat=3>(q:inout [pow2(K)]Bit, d:in Bit) { q[7] := d }
cell Top<N:nat=2, M:nat=N+1>(q:inout [pow2(M)]Bit, d:in Bit) {
    place Leaf<M>(q:q, d:d)
}";
    for (source, step) in [
        (READ, json!({"drive":{"q":0}, "expect":{"d":0}})),
        (WRITE, json!({"drive":{"d":0}, "expect":{"q":"0zzz"}})),
    ] {
        let p = TestProject::new();
        p.write("top.syl", source);
        let plan = json!({"schema_version":1,"top":"Top","params":{"N":1},"steps":[step]});
        p.write("plan.json", &plan.to_string());
        let previous = p.write("previous_test.json", "keep");

        let run = |cmd| {
            p.run(
                "",
                &[
                    cmd,
                    "top.syl",
                    "--top",
                    "Top",
                    "--param",
                    "N=1",
                    "--diagnostics-format=json",
                ],
            )
        };
        let check = run("check");
        failure(&check);
        let expected = report(&check);
        let diag = &expected["diagnostics"][0];
        assert_eq!(diag["code"], "E_MIDDLE_DRIVER_PLACE_OUT_OF_BOUNDS");
        assert_eq!(diag["location"]["start_line"], 3);
        assert_eq!(diag["related"][0]["location"]["start_line"], 1);
        for out in [
            run("sim"),
            test(&p, &[]),
            test(&p, &["--case-out", "new_test.json"]),
            test(&p, &["--case-out", "previous_test.json"]),
        ] {
            failure(&out);
            assert_eq!(report(&out), expected);
        }
        assert!(!p.0.join("new_test.json").exists());
        assert_eq!(fs::read_to_string(previous).unwrap(), "keep");

        let invalid_override = test(&p, &["--resource", "unknown_test.hex=missing_test.hex"]);
        failure(&invalid_override);
        assert_eq!(report(&invalid_override)["diagnostics"][0]["code"], "E_CLI");
    }
}

#[test]
fn plan_instance_checks_preserve_top_spelling_defaults_and_failure_evidence() {
    let p = TestProject::new();
    p.write("top.syl", READ);
    for (top, expected) in [("Top", 0), ("top.Top", 0), ("Top", 1)] {
        let plan = json!({
            "schema_version":1, "top":top, "params":{"N":2},
            "steps":[{"drive":{"q":0}, "expect":{"d":expected}}]
        });
        p.write("plan.json", &plan.to_string());
        let case_name = format!("{top}_{expected}_test.json");
        let out = test(&p, &["--case-out", &case_name]);
        let result = results(&out);
        assert_eq!(result["top"], top);
        assert_eq!(result["ticks"], 1);
        let case: Value = serde_json::from_slice(&fs::read(p.0.join(case_name)).unwrap()).unwrap();
        assert_eq!(case["top"], top);
        assert_eq!(case["instance"]["top"], "top.Top");
        assert_eq!(case["instance"]["defaulted"], json!(["M"]));
        if expected == 0 {
            success(&out);
            assert_eq!(result["status"], "PASS");
            assert_eq!(case["kind"], "pass");
        } else {
            assert_eq!(out.status.code(), Some(1));
            assert_eq!(result["failure"]["code"], "E_TEST_EXPECT");
            assert_eq!(case["kind"], "mismatch");
            assert_eq!(case["expected"]["code"], "E_TEST_EXPECT");
        }
    }
}

#[test]
fn plan_instance_selection_and_parameter_errors_keep_the_simulation_code() {
    let p = TestProject::new();
    p.write("top.syl", READ);
    for (top, params) in [("Top", json!({"UNKNOWN": 2})), ("Unknown", json!({"N": 2}))] {
        let plan = json!({
            "schema_version":1, "top":top, "params":params,
            "steps":[{"drive":{"q":0}, "expect":{"d":0}}]
        });
        p.write("plan.json", &plan.to_string());
        let out = test(&p, &[]);
        failure(&out);
        assert_eq!(report(&out)["diagnostics"][0]["code"], "E_SIM");
    }
}
