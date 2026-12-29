use super::*;

const GUARDED: &str = r#"cell Guard(clk:in Clock, rst:in Reset<Sync,ActiveLow>, enabled:in Bit, data:in Bit) {
    assert(not enabled or data, "known false")
}
cell Top(clk:in Clock, rst:in Reset<Sync,ActiveLow>, enabled:in Bit, data:in Bit) -> q:Bit {
    let guard = place Guard(clk:clk, rst:rst, enabled:enabled, data:data)
    q := 1
}"#;

fn simulate(p: &TestProject, args: &[&str]) -> Output {
    let mut command = vec![
        "sim",
        "top.syl",
        "--top",
        "Top",
        "--diagnostics-format",
        "json",
    ];
    command.extend_from_slice(args);
    p.run("", &command)
}

fn expect_failure(out: &Output, line: u64, message: &str) {
    failure(out);
    let d = &report(out)["diagnostics"][0];
    assert_eq!(d["code"], "E_SIM", "{d}");
    assert_eq!(d["location"]["file"], "top.syl", "{d}");
    assert_eq!(d["location"]["start_line"], line, "{d}");
    assert!(d["message"].as_str().unwrap().contains(message), "{d}");
}

#[test]
fn fail_on_x_reports_indeterminate_internal_checks_at_the_sampled_edge() {
    let p = TestProject::new();
    p.write("top.syl", GUARDED);
    for (rst, data, reason) in [
        (json!(1), json!("x"), "condition"),
        (json!(1), json!("z"), "condition"),
        (json!("x"), json!(0), "reset"),
        (json!("z"), json!(0), "reset"),
    ] {
        let steps = json!([
            {"drive":{"rst":0, "enabled":1, "data":"x"}, "clocks":["clk"], "expect":{"q":1}},
            {"drive":{"rst":rst, "data":data}, "clocks":["clk"], "expect":{"q":1}}
        ]);
        p.write("steps.json", &steps.to_string());
        success(&simulate(&p, &["--stimulus", "steps.json"]));
        expect_failure(
            &simulate(&p, &["--stimulus", "steps.json", "--fail-on-x"]),
            2,
            &format!("cycle 2, Top.guard.assert[0]: assertion {reason} is unknown"),
        );
    }
}

#[test]
fn strict_checks_respect_clock_reset_and_known_dominating_bits() {
    let p = TestProject::new();
    p.write("top.syl", GUARDED);
    let mut steps = vec![
        json!({"drive":{"rst":0, "enabled":1, "data":"x"}, "clocks":["clk"]}),
        json!({"drive":{"rst":1, "enabled":0, "data":"z"}, "clocks":["clk"]}),
        json!({"drive":{"enabled":"x", "data":1}, "clocks":["clk"]}),
        json!({"drive":{"enabled":1, "data":"z"}}),
    ];
    let args = ["--stimulus", "steps.json", "--fail-on-x"];
    p.write("steps.json", &json!(steps).to_string());
    success(&simulate(&p, &args));
    steps.push(json!({"drive":{"data":0}, "clocks":["clk"]}));
    p.write("steps.json", &json!(steps).to_string());
    for mode in [&args[..2], &args[..]] {
        expect_failure(
            &simulate(&p, mode),
            2,
            "cycle 4, Top.guard.assert[0]: known false",
        );
    }
}

#[test]
fn strict_automatic_and_batch_runs_replay_the_first_unknown_before_commit() {
    let p = TestProject::new();
    p.write(
        "top.syl",
        "cell Top(clk:in Clock) -> q:Bit {
    reg cold:Bit
    next cold := 0
    assert(not cold)
    q := 1
}",
    );
    success(&simulate(&p, &["--cycles", "2"]));
    success(&simulate(&p, &["--cycles", "0", "--fail-on-x"]));
    let message = "cycle 1, Top.assert[0]: assertion condition is unknown";
    expect_failure(&simulate(&p, &["--cycles", "2", "--fail-on-x"]), 4, message);
    let out = simulate(
        &p,
        &[
            "--batch",
            "3",
            "--cycles",
            "2",
            "--fail-on-x",
            "--replay-vcd",
            "failure.vcd",
        ],
    );
    expect_failure(&out, 4, &format!("batch 0, {message}"));
    assert!(
        fs::read_to_string(p.0.join("failure.vcd"))
            .unwrap()
            .contains("#2\n")
    );
}

#[test]
fn an_unknown_plan_assertion_requires_explicit_strict_simulation_to_reproduce() {
    let p = TestProject::new();
    p.write("top.syl", GUARDED);
    p.write(
        "plan.json",
        &json!({
            "schema_version":1, "top":"Top",
            "clocks":{"clk":{"period":1}}, "resets":{"rst":{"ticks":1}},
            "steps":[{"ticks":2, "drive":{"enabled":1, "data":"x"}}]
        })
        .to_string(),
    );
    let out = p.run(
        "",
        &[
            "test",
            "top.syl",
            "--plan",
            "plan.json",
            "--replay",
            "steps.json",
            "--json",
            "--diagnostics-format",
            "json",
        ],
    );
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert_eq!(report(&out)["diagnostics"][0]["code"], "E_TEST_UNKNOWN");
    let plan: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(plan["assertions"], 1);
    assert_eq!(plan["failure"]["cycle"], 2);
    assert_eq!(plan["replay"]["kind"], "plan_only");
    success(&simulate(&p, &["--stimulus", "steps.json"]));
    expect_failure(
        &simulate(&p, &["--stimulus", "steps.json", "--fail-on-x"]),
        2,
        plan["failure"]["message"].as_str().unwrap(),
    );
}

#[test]
fn a_matching_reference_output_cannot_hide_an_indeterminate_extern_assertion() {
    let p = TestProject::new();
    p.write(
        "top.syl",
        "extern cell External(d:in Bit, y:out Bit)
cell Top(clk:in Clock, enabled:in Bit, data:in Bit) -> y:Bit {
    signal internal: Bit
    let ip = place External(d:data, y:internal)
    assert(not enabled or internal)
    y := 0
}",
    );
    // The peer echoes d to y at the extern, and returns zero at the top.
    p.write("echo.py", include_str!("model_peer_test.py"));
    let args = [
        "--extern-model",
        "Top.ip=echo.py",
        "--reference-model",
        "echo.py",
        "--stimulus",
        "steps.json",
        "--fail-on-x",
    ];
    for enabled in [0, 1] {
        p.write(
            "steps.json",
            &json!([{
                "drive":{"enabled":enabled, "data":"z"}, "clocks":["clk"], "expect":{"y":0}
            }])
            .to_string(),
        );
        success(&simulate(&p, &args[..args.len() - 1]));
        let out = simulate(&p, &args);
        if enabled == 0 {
            success(&out);
        } else {
            expect_failure(
                &out,
                5,
                "cycle 1, Top.assert[0]: assertion condition is unknown",
            );
        }
    }
}
