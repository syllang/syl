use super::*;

const PIPE: &str = "cell Pipe<N:nat=2,W:nat=N+1>(x:in UInt<W>)->y:UInt<W> {
    signal inner:UInt<W> := x
    y:=inner
}
cell Other(x:in UInt<3>)->y:UInt<3> { y:=x }";
const SAVED: &str = "saved_test.json";
const SELECT: &[&str] = &["--instance", SAVED];

fn export(p: &TestProject, top: &str, options: &[&str]) {
    success(
        &p.run(
            "",
            &[
                &["instance", "dut_test.syl", "--top", top, "--out", SAVED][..],
                options,
            ]
            .concat(),
        ),
    );
}

fn pipe(params: Value, top: &str) -> Value {
    json!({
        "schema_version":1,"top":top,"params":params,
        "observe":{"data":"inner"},
        "steps":[{"drive":{"x":3},"expect":{"@data":3,"y":3}}]
    })
}

fn reject_without_effects(p: &TestProject, extra: &[&str], code: &str) -> Value {
    let previous = p.write("previous_test.json", "keep");
    let wave = p.write("previous_test.vcd", "keep");
    let saved = fs::read(p.0.join(SAVED)).unwrap();
    let out = run(
        p,
        &[
            SELECT,
            extra,
            &[
                "--replay",
                "previous_test.json",
                "--case-out",
                "rejected_test.json",
                "--failure-vcd",
                "previous_test.vcd",
            ],
        ]
        .concat(),
    );
    failure(&out);
    let diagnostic = &report(&out)["diagnostics"][0];
    assert_eq!(diagnostic["code"], code, "{out:?}");
    assert!(!p.0.join("rejected_test.json").exists());
    assert_eq!(fs::read_to_string(previous).unwrap(), "keep");
    assert_eq!(fs::read_to_string(wave).unwrap(), "keep");
    assert_eq!(fs::read(p.0.join(SAVED)).unwrap(), saved);
    diagnostic.clone()
}

#[test]
fn equivalent_top_and_effective_parameters_preserve_the_plan_as_written() {
    let p = TestProject::new();
    p.write("dut_test.syl", PIPE);
    export(&p, "dut_test.Pipe", &["--param", "N=2"]);
    let saved = read(&p, SAVED);
    assert_eq!(saved["defaulted"], json!(["W"]));
    for (top, params, defaulted) in [
        ("Pipe", json!({}), json!(["N", "W"])),
        ("dut_test.Pipe", json!({"W":3}), json!(["N"])),
        ("Pipe", json!({"N":2,"W":3}), json!([])),
    ] {
        p.write("plan_test.json", &pipe(params, top).to_string());
        let out = run(&p, &[SELECT, &["--case-out", "case_test.json"]].concat());
        success(&out);
        let baseline = run(&p, &["--case-out", "baseline_test.json"]);
        success(&baseline);
        assert_eq!(out.stdout, baseline.stdout);
        let report: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(report["top"], top);
        assert_eq!(report["params"], json!({"N":2,"W":3}));
        assert_eq!(
            report["observations"]["data"]["path"],
            format!("{top}.inner")
        );
        let case = read(&p, "case_test.json");
        assert_eq!(case, read(&p, "baseline_test.json"));
        assert_eq!(case["instance"]["top"], "dut_test.Pipe");
        assert_eq!(case["instance"]["defaulted"], defaulted);
        assert_eq!(read(&p, SAVED), saved);
    }
    let out = run(&p, &[SELECT, &["--case-out", SAVED]].concat());
    failure(&out);
    assert_eq!(report(&out)["diagnostics"][0]["code"], "E_CLI");
    assert_eq!(read(&p, SAVED), saved);
}

#[test]
fn saved_parameters_never_supply_omitted_or_missing_plan_choices() {
    let p = TestProject::new();
    p.write("dut_test.syl", PIPE);
    export(&p, "Pipe", &["--param", "N=3"]);
    for (top, params, reason) in [
        ("Pipe", json!({}), "parameters"),
        ("Pipe", json!({"N":3,"W":3}), "parameters"),
        ("Other", json!({}), "top"),
    ] {
        p.write("plan_test.json", &pipe(params, top).to_string());
        let diagnostic = reject_without_effects(&p, &[], "E_TEST_PLAN");
        assert!(
            diagnostic["message"].as_str().unwrap().contains(reason),
            "{diagnostic}"
        );
    }
    p.write("plan_test.json", &pipe(json!({"N":3}), "Pipe").to_string());
    let out = p.run(
        "",
        &[
            "--instance",
            SAVED,
            "test",
            "dut_test.syl",
            "--plan",
            "plan_test.json",
        ],
    );
    success(&out);
    assert!(String::from_utf8_lossy(&out.stdout).contains("Pipe.inner=0011"));
    export(&p, "Pipe", &["--template"]);
    let diagnostic = reject_without_effects(&p, &[], "E_CLI");
    assert!(diagnostic["message"].as_str().unwrap().contains("concrete"));
    p.write("dut_test.syl", &PIPE.replace("N:nat=2", "N:nat"));
    export(&p, "Pipe", &["--param", "N=3"]);
    p.write("plan_test.json", &pipe(json!({}), "Pipe").to_string());
    let diagnostic = reject_without_effects(&p, &[], "E_SIM");
    assert!(
        diagnostic["message"]
            .as_str()
            .unwrap()
            .contains("missing parameter"),
        "{diagnostic}"
    );
}

#[test]
fn instance_verification_precedes_the_plan_and_preserves_pinned_images() {
    let p = TestProject::new();
    p.write(
        "dut_test.syl",
        r#"cell Rom(clk:in Clock) -> q:UInt<8> {
        @mem_init_file("fw_test.hex")
        mem bank:[2] UInt<8>
        q:=mem_read_comb(bank,0)
    }"#,
    );
    let image = ["--resource", "fw_test.hex=override_test.hex"];
    p.write("override_test.hex", "5a\n01\n");
    p.write("fw_test.hex", "00\n00\n");
    export(&p, "Rom", &image);
    p.write(
        "plan_test.json",
        &json!({
            "schema_version":1,"top":"Rom","clocks":{"clk":{"period":1}},
            "steps":[{"expect":{"q":90}}]
        })
        .to_string(),
    );
    let args = [SELECT, &image].concat();
    success(&run(&p, &args));
    reject_without_effects(&p, &[], "E_RESOURCE");
    p.write("override_test.hex", "ff\n01\n");
    p.write("plan_test.json", "malformed");
    let diagnostic = reject_without_effects(&p, &image, "E_RESOURCE");
    assert_eq!(diagnostic["location"]["file"], "dut_test.syl");
    assert_eq!(
        fs::read_to_string(p.0.join("override_test.hex")).unwrap(),
        "ff\n01\n"
    );
}

#[test]
fn no_plan_still_rejects_a_saved_instance_before_loading_it() {
    let p = TestProject::new();
    p.write("dut_test.syl", PIPE);
    let out = p.run("", &["test", "dut_test.syl", "--instance", SAVED, JSON]);
    failure(&out);
    let diagnostic = &report(&out)["diagnostics"][0];
    assert_eq!(diagnostic["code"], "E_CLI");
    assert!(
        diagnostic["message"]
            .as_str()
            .unwrap()
            .contains("--instance requires --plan")
    );
}

#[test]
fn saved_identity_does_not_disambiguate_the_plans_short_name() {
    let p = TestProject::new();
    p.write("left_test.syl", PIPE);
    p.write("right_test.syl", PIPE);
    let files = &["left_test.syl", "right_test.syl"];
    success(
        &p.run(
            "",
            &[
                &["instance", "--top", "left_test.Pipe", "--out", SAVED][..],
                files,
            ]
            .concat(),
        ),
    );
    for (top, code) in [
        ("left_test.Pipe", None),
        ("right_test.Pipe", Some("E_TEST_PLAN")),
        ("Pipe", Some("E_SIM")),
    ] {
        p.write("plan_test.json", &pipe(json!({}), top).to_string());
        let out = p.run(
            "",
            &[
                &["test", "--plan", "plan_test.json", JSON][..],
                files,
                SELECT,
            ]
            .concat(),
        );
        if let Some(code) = code {
            failure(&out);
            assert_eq!(report(&out)["diagnostics"][0]["code"], code, "{out:?}");
        } else {
            success(&out);
        }
    }
}

#[test]
fn canonical_child_path_from_a_verified_trace_works_in_a_short_name_plan() {
    let p = TestProject::new();
    p.write(
        "dut_test.syl",
        include_str!("../../../../examples/mvp/counter.syl"),
    );
    export(&p, "CounterPair", &["--param", "W=4"]);
    let trace_args = [
        "dut_test.syl",
        "--instance",
        SAVED,
        "--vcd",
        "counts_test.vcd",
    ];
    success(&p.run("", &[&["sim", "--cycles", "2"][..], &trace_args].concat()));
    let traced = p.run(
        "",
        &[
            &[
                "trace",
                "--json",
                "--signal",
                "dut_test.CounterPair.left.count",
            ][..],
            &trace_args,
        ]
        .concat(),
    );
    success(&traced);
    let trace: Value = serde_json::from_slice(&traced.stdout).unwrap();
    assert_eq!(trace["vcd"]["provenance"]["status"], "verified");
    let path = &trace["signals"][0]["path"];
    assert_eq!(path, "dut_test.CounterPair.left.count");
    let mut plan = json!({
        "schema_version":1, "top":"CounterPair","params":{"W":4},
        "clocks":{"clk":{"period":1}},"resets":{"rst":{"ticks":1}},
        "observe":{"count":path},
        "steps":[
            {"drive":{"enable_left":1,"enable_right":0,"clear":0}},
            {"expect":{"@count":1}}
        ]
    });
    p.write("plan_test.json", &plan.to_string());
    let ok = run(&p, SELECT);
    success(&ok);
    let actual: Value = serde_json::from_slice(&ok.stdout).unwrap();
    assert_eq!(
        actual["observations"]["count"]["path"],
        "CounterPair.left.count"
    );
    assert_eq!(actual["observations"]["count"]["value"], "0001");

    plan["steps"][1]["expect"]["@count"] = json!(2);
    p.write("plan_test.json", &plan.to_string());
    let failed = run(&p, &[SELECT, &["--case-out", "case_test.json"]].concat());
    assert_eq!(report(&failed)["diagnostics"][0]["code"], "E_TEST_EXPECT");
    let case = read(&p, "case_test.json");
    assert_eq!(case["kind"], "plan_only");
    assert_eq!(case["expected"]["path"], "CounterPair.left.count");
    assert_eq!(case["expected"]["location"]["module"], "dut_test.Counter");
    assert_eq!(case["plan_json"], plan.to_string());
    replay::playback(&p, &[], "unreplayable");

    let raw = fs::read_to_string(p.0.join("case_test.json")).unwrap();
    for wrong in [
        "other.CounterPair.left.count",
        "dut_test.CounterPairX.left.count",
        "dut_test.Counter.left.count",
    ] {
        plan["observe"]["count"] = json!(wrong);
        let changed = plan.to_string();
        p.write("plan_test.json", &changed);
        reject_without_effects(&p, &[], "E_TEST_PLAN");

        // Recompute both checksums to exercise path validation at import.
        let edited = strict::replace(&raw, path.as_str().unwrap(), wrong);
        let hash = format!("{:x}", Sha256::digest(changed.as_bytes()));
        let edited = strict::replace(&edited, case["plan_sha256"].as_str().unwrap(), &hash);
        p.write("case_test.json", &edited);
        let invalid = replay::playback(&p, &[], "invalid");
        assert!(!invalid["message"].as_str().unwrap().contains("checksum"));
    }
}
