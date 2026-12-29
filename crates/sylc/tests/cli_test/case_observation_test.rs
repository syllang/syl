use super::{replay::playback, *};

const REGISTER: &str = "cell Pipeline(clk:in Clock,rst:in Reset,i:in UInt<4>)->y:UInt<4> {
    reg q:UInt<4> reset(rst,0)
    next q:=i
    y:=q
}";

fn pipeline() -> (TestProject, Value) {
    let p = TestProject::new();
    p.write("dut_test.syl", REGISTER);
    let doc = json!({
        "schema_version":1,"top":"Pipeline","observe":{"stage":"q"},
        "clocks":{"clk":{"period":1}},"resets":{"rst":{"ticks":1}},
        "steps":[{"drive":{"i":0}},{"drive":{"i":"1x0z"},"expect":{"y":"1x0z"}}]
    });
    (p, doc)
}

#[test]
fn selected_values_are_visible_without_trace_capture() {
    let (p, mut doc) = pipeline();
    p.write("plan_test.json", &doc.to_string());
    let out = run(&p, &[]);
    success(&out);
    let data: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(
        data["observations"],
        json!({
            "stage":{"path":"Pipeline.q","value":"1x0z","width":4,"tick":1,"cycle":2,"phase":"post"}
        })
    );
    assert_eq!(data["replay"], Value::Null);
    let out = p.run("", &["test", "dut_test.syl", "--plan", "plan_test.json"]);
    success(&out);
    assert!(
        String::from_utf8_lossy(&out.stdout)
            .contains("observe @stage Pipeline.q=1x0z width=4 tick=1 cycle=2 phase=post")
    );
    doc.as_object_mut().unwrap().remove("observe");
    p.write("plan_test.json", &doc.to_string());
    let plain: Value = serde_json::from_slice(&run(&p, &[]).stdout).unwrap();
    assert!(plain.get("observations").is_none());
}

#[test]
fn internal_failure_preserves_the_original_verdict_and_plan_for_another_run() {
    for clocked in [false, true] {
        let (p, mut doc) = pipeline();
        let (phase, code, actual) = if clocked {
            doc["monitors"] =
                json!({"before":{"clock":"clk","when":{"rst":0},"expect":{"@stage":3}}});
            ("pre", "E_TEST_MONITOR", "0000")
        } else {
            doc["steps"][1]["expect"]["@stage"] = json!(3);
            ("post", "E_TEST_EXPECT", "1x0z")
        };
        let plan = serde_json::to_string_pretty(&doc).unwrap();
        p.write("plan_test.json", &plan);
        let out = run(
            &p,
            &[
                "--case-out",
                "case_test.json",
                "--replay",
                "raw_test.json",
                "--failure-vcd",
                "failure_test.vcd",
                "--minimize",
            ],
        );
        assert_eq!(out.status.code(), Some(1), "{out:?}");
        let diag = &report(&out)["diagnostics"][0];
        assert_eq!(diag["code"], code, "{out:?}");
        assert_eq!(diag["location"]["file"], "dut_test.syl");
        let result: Value = serde_json::from_slice(&out.stdout).unwrap();
        let case = read(&p, "case_test.json");
        assert_eq!(case["kind"], "plan_only");
        assert_eq!(case["replay_cycle"], Value::Null);
        assert_eq!(case["expected"]["phase"], phase);
        assert_eq!(case["expected"]["location"]["line"], 2);
        assert_eq!(case["expected"]["path"], "Pipeline.q");
        assert_eq!(case["expected"]["expected"], "0011");
        assert_eq!(case["expected"]["observed"], actual);
        assert_eq!(case["plan_json"], plan);
        assert_eq!(case["stimulus"], read(&p, "raw_test.json"));
        assert!(
            case["stimulus"]
                .as_array()
                .unwrap()
                .iter()
                .all(|step| step.get("expect").is_none())
        );
        assert_eq!(result["replay"]["attempts"], 0);
        assert!(fs::metadata(p.0.join("failure_test.vcd")).unwrap().len() > 0);
        playback(&p, &[], "unreplayable");
        let other = TestProject::new();
        other.write("dut_test.syl", REGISTER);
        other.write("plan_test.json", case["plan_json"].as_str().unwrap());
        let rerun: Value = serde_json::from_slice(&run(&other, &[]).stdout).unwrap();
        assert_eq!(rerun["failure"], result["failure"]);
        assert_eq!(rerun["observations"], result["observations"]);
    }
}

#[test]
fn hardware_assertion_reports_original_state_even_when_the_replay_is_shorter() {
    let p = fixture();
    let mut doc: Value = serde_json::from_str(PLAN).unwrap();
    doc["observe"] = json!({"old":"previous","new":"BackpressureProbe.data","stall":"stalled"});
    p.write("plan_test.json", &doc.to_string());
    let out = run(&p, &["--case-out", "case_test.json", "--minimize"]);
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    let result: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(result["failure"]["cycle"], 19);
    assert_eq!(result["replay"]["cycle"], 4);
    for (name, bits) in [("old", "00000001"), ("new", "00000010"), ("stall", "1")] {
        let sample = &result["observations"][name];
        assert_eq!(sample["value"], bits);
        assert_eq!(sample["phase"], "rising");
        assert_eq!(sample["tick"], 18);
    }
    playback(&p, &[], "reproduced");
}
