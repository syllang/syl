use super::*;

pub(super) fn playback(p: &TestProject, args: &[&str], status: &str) -> Value {
    let out = p.run(
        "",
        &[
            &[
                "replay",
                "dut_test.syl",
                "--case",
                "case_test.json",
                "--json",
                JSON,
            ][..],
            args,
        ]
        .concat(),
    );
    let doc: Value = serde_json::from_slice(&out.stdout).unwrap_or_else(|e| panic!("{e}: {out:?}"));
    assert_eq!(doc["schema_version"], 1, "{out:?}");
    assert_eq!(doc["mode"], "case");
    assert_eq!(doc["status"], status, "{out:?}");
    if status == "reproduced" {
        success(&out);
        assert_eq!(report(&out)["diagnostics"], json!([]));
    } else {
        assert_eq!(out.status.code(), Some(1), "{out:?}");
        let code = match status {
            "invalid" => "E_REPLAY_INPUT",
            "error" => "E_CLI",
            _ => "E_REPLAY_MISMATCH",
        };
        assert_eq!(report(&out)["diagnostics"][0]["code"], code, "{out:?}");
    }
    doc
}

const OUTPUTS: &[&str] = &[
    "--stimulus-out",
    "steps_test.json",
    "--vcd",
    "replay_test.vcd",
];

#[test]
fn only_the_source_and_case_are_needed_to_reproduce_the_original_assertion() {
    let p = fixture();
    let out = run(
        &p,
        &[
            "--minimize",
            "--case-out",
            "case_test.json",
            "--replay",
            "raw_test.json",
            "--failure-vcd",
            "failure_test.vcd",
        ],
    );
    assert_eq!(report(&out)["diagnostics"][0]["code"], "E_TEST_ASSERT");
    fs::remove_file(p.0.join("plan_test.json")).unwrap();
    let result = playback(&p, OUTPUTS, "reproduced");
    assert_eq!(result["top"], "BackpressureProbe");
    assert_eq!(result["original_cycle"], 19);
    assert_eq!(result["replay_cycle"], 4);
    assert_eq!(result["seed"], 7);
    let expected = &result["expected"];
    let event = &result["observed"];
    assert_eq!(event["cycle"], 4);
    assert_eq!(event["step"], 3);
    assert_eq!(event["phase"], "rising");
    assert_eq!(event["assertion_id"], 0);
    assert_eq!(event["path"], expected["path"]);
    assert_eq!(event["message"], "payload changed under backpressure");
    assert_eq!(event["location"]["line"], 26);
    assert_eq!(event["location"]["column"], 5);
    for (old, new) in [
        ("raw_test.json", "steps_test.json"),
        ("failure_test.vcd", "replay_test.vcd"),
    ] {
        assert_eq!(
            fs::read(p.0.join(old)).unwrap(),
            fs::read(p.0.join(new)).unwrap()
        );
    }
    let out = p.run("", &["replay", "dut_test.syl", "--case", "case_test.json"]);
    success(&out);
    let message = String::from_utf8(out.stdout).unwrap();
    assert!(message.contains("cycle 4") && message.contains("original cycle 19"));
    assert!(message.contains(":26:5"));
    assert_eq!(
        result,
        playback(
            &p,
            &["--top", "BackpressureProbe", "--param", "INJECT=true"],
            "reproduced"
        )
    );
}

#[test]
fn standalone_handoff_rebases_only_the_matching_source_prefix() {
    for top in ["BackpressureProbe", "ip.dut_test.BackpressureProbe"] {
        let source = TestProject::new();
        source.write("ip/dut_test.syl", DUT);
        source.write("plan_test.json", &PLAN.replace("BackpressureProbe", top));
        let out = source.run(
            "",
            &[
                "test",
                "ip/dut_test.syl",
                "--plan",
                "plan_test.json",
                "--minimize",
                "--case-out",
                "case_test.json",
                JSON,
            ],
        );
        assert_eq!(
            report(&out)["diagnostics"][0]["code"],
            "E_TEST_ASSERT",
            "{out:?}"
        );
        let recipient = TestProject::new();
        for (old, new) in [
            ("ip/dut_test.syl", "dut_test.syl"),
            ("case_test.json", "case_test.json"),
        ] {
            fs::copy(source.0.join(old), recipient.0.join(new)).unwrap();
        }
        let doc = playback(&recipient, &[], "reproduced");
        assert_eq!(doc["observed"]["location"]["line"], 26);
        assert_eq!(doc["observed"]["cycle"], 4);
    }
}

#[test]
fn changes_to_inputs_and_outcomes_never_publish_verified_artifacts() {
    let p = fixture();
    capture(&p);
    for file in ["steps_test.json", "replay_test.vcd"] {
        p.write(file, "saved");
    }
    for args in [
        ["--param", "INJECT=false"],
        ["--top", "Another"],
        ["--param", "EXTRA=1"],
    ] {
        let doc = playback(&p, &[OUTPUTS, &args].concat(), "input_mismatch");
        assert_eq!(doc["observed"], Value::Null);
    }
    let compare = &[OUTPUTS, &["--compare-source"]].concat();
    p.write(
        "dut_test.syl",
        &DUT.replace("advance := active\n", "advance := active and ready\n"),
    );
    playback(&p, OUTPUTS, "input_mismatch");
    playback(&p, compare, "passed");
    p.write("dut_test.syl", &DUT.replace("changed under", "moved under"));
    let doc = playback(&p, compare, "different_failure");
    assert_eq!(
        doc["observed"]["message"],
        "payload moved under backpressure"
    );
    p.write(
        "dut_test.syl",
        &DUT.replace("not stalled or (active and (data eq previous))", "active"),
    );
    let doc = playback(&p, compare, "different_failure");
    assert_eq!(doc["observed"]["cycle"], 2);
    p.write(
        "dut_test.syl",
        &format!("{DUT}// same failure in a different source\n"),
    );
    let doc = playback(&p, compare, "input_mismatch");
    assert_eq!(doc["observed"]["cycle"], 4);
    p.write("dut_test.syl", &DUT.replace("bool = false", "bool = true"));
    playback(&p, OUTPUTS, "input_mismatch");
    for file in ["steps_test.json", "replay_test.vcd"] {
        assert_eq!(fs::read_to_string(p.0.join(file)).unwrap(), "saved");
    }
}

#[test]
fn neither_the_input_case_nor_the_source_can_alias_replay_outputs() {
    let p = fixture();
    let case = capture(&p);
    let saved = p.write("old_test.json", "saved");
    for (old, new) in [
        ("old_test.json", "old_alias_test.json"),
        ("case_test.json", "case_alias_test.json"),
    ] {
        fs::hard_link(p.0.join(old), p.0.join(new)).unwrap();
    }
    for path in [
        "old_test.json",
        "old_alias_test.json",
        "case_test.json",
        "case_alias_test.json",
        "dut_test.syl",
    ] {
        playback(
            &p,
            &["--vcd", "old_test.json", "--stimulus-out", path],
            "error",
        );
        assert_eq!(fs::read_to_string(&saved).unwrap(), "saved");
        assert_eq!(fs::read_to_string(p.0.join("dut_test.syl")).unwrap(), DUT);
        assert_eq!(read(&p, "case_test.json"), case);
    }
}

#[test]
fn pre_edge_monitor_and_finish_only_scoreboard_retain_their_sampling_boundaries() {
    let p = TestProject::new();
    p.write(
        "dut_test.syl",
        "cell Top(clk:in Clock,d:in Bit)->q:Bit{q:=d}",
    );
    let mut plan = json!({
        "schema_version":1,"top":"Top","clocks":{"clk":{"period":1}},
        "steps":[{"drive":{"d":1}}],
        "monitors":{"guard":{"clock":"clk","when":{"d":1},"expect":{"q":0}}}
    });
    p.write("plan_test.json", &plan.to_string());
    let out = run(&p, &["--case-out", "case_test.json"]);
    assert_eq!(
        report(&out)["diagnostics"][0]["code"],
        "E_TEST_MONITOR",
        "{out:?}"
    );
    let doc = playback(&p, &[], "reproduced");
    assert_eq!(doc["observed"]["phase"], "pre");
    assert_eq!(doc["observed"]["cycle"], 0);
    assert_eq!(doc["expected"]["observer"], "guard");
    plan.as_object_mut().unwrap().remove("monitors");
    plan["scoreboards"] =
        json!({"queue":{"clock":"clk","when":{"d":1},"port":"q","expected":[1,0]}});
    p.write("plan_test.json", &plan.to_string());
    let out = run(&p, &["--case-out", "case_test.json"]);
    assert_eq!(
        report(&out)["diagnostics"][0]["code"],
        "E_TEST_SCOREBOARD",
        "{out:?}"
    );
    let doc = playback(&p, &[], "unreplayable");
    assert_eq!(doc["expected"]["phase"], "finish");
    assert_eq!(doc["expected"]["transaction"], 1);
}

#[test]
fn changing_even_an_unread_memory_word_invalidates_the_case() {
    let p = TestProject::new();
    p.write(
        "dut_test.syl",
        r#"cell Top(clk:in Clock, addr:in UInt<1>)->y:UInt<8>{
            @mem_init_file("fw_test.hex") mem words:[2] UInt<8>
            y:=mem_read_comb(words,addr)
        }"#,
    );
    p.write(
        "plan_test.json",
        &json!({
            "schema_version":1, "top":"Top","clocks":{"clk":{"period":1}},
            "steps":[{"drive":{"addr":0},"expect":{"y":1}}]
        })
        .to_string(),
    );
    p.write("fw_test.hex", "00\n01\n");
    let out = run(&p, &["--case-out", "case_test.json"]);
    assert_eq!(
        report(&out)["diagnostics"][0]["code"],
        "E_TEST_EXPECT",
        "{out:?}"
    );
    playback(&p, &[], "reproduced");
    playback(&p, &["--stimulus-out", "fw_test.hex"], "error");
    assert_eq!(
        fs::read_to_string(p.0.join("fw_test.hex")).unwrap(),
        "00\n01\n"
    );
    p.write("fw_test.hex", "00\n02\n");
    playback(&p, &[], "input_mismatch");
    playback(&p, &["--compare-source"], "input_mismatch");
}
