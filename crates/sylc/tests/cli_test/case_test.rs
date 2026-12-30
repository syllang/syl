use super::*;
use sha2::{Digest, Sha256};

#[path = "case_instance_test.rs"]
mod instance_test;
#[path = "case_observation_test.rs"]
mod observation_test;
#[path = "case_replay_test.rs"]
mod replay;
#[path = "case_resource_test.rs"]
mod resources;
#[path = "case_read_test.rs"]
mod strict;

const DUT: &str = include_str!("../../../../examples/verification/backpressure_test.syl");
const PLAN: &str = include_str!("../../../../examples/verification/backpressure_test.json");
const JSON: &str = "--diagnostics-format=json";

fn read(project: &TestProject, name: &str) -> Value {
    serde_json::from_slice(&fs::read(project.0.join(name)).unwrap()).unwrap()
}

fn fixture() -> TestProject {
    let p = TestProject::new();
    p.write("dut_test.syl", DUT);
    p.write("plan_test.json", PLAN);
    p
}

fn run(p: &TestProject, extra: &[&str]) -> Output {
    p.run(
        "",
        &[
            &[
                "test",
                "dut_test.syl",
                "--plan",
                "plan_test.json",
                "--json",
                JSON,
            ][..],
            extra,
        ]
        .concat(),
    )
}

fn capture(p: &TestProject) -> Value {
    let out = run(p, &["--case-out", "case_test.json", "--minimize"]);
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert_eq!(report(&out)["diagnostics"][0]["code"], "E_TEST_ASSERT");
    read(p, "case_test.json")
}

#[test]
fn portable_case_tracks_effective_parameters_both_cycles_and_source_without_changing_raw_replay() {
    let p = fixture();
    let case = capture(&p);
    let original = fs::read(p.0.join("case_test.json")).unwrap();
    assert!(!String::from_utf8_lossy(&original).contains(p.0.to_str().unwrap()));
    assert_eq!(case["schema_version"], 1);
    assert_eq!(case["top"], "BackpressureProbe");
    assert_eq!(case["seed"], 7);
    assert_eq!(case["plan_sha256"], format!("{:x}", Sha256::digest(PLAN)));
    assert!(case.get("plan_json").is_none());
    let instance = &case["instance"];
    assert_eq!(instance["mode"], "concrete");
    assert_eq!(instance["parameters"], json!({"INJECT":true}));
    assert_eq!(instance["defaulted"], json!([]));
    assert_eq!(
        instance["inputs"][0]["sha256"],
        format!("{:x}", Sha256::digest(DUT))
    );
    assert_eq!(case["kind"], "assertion");
    assert_eq!(case["original_steps"], 19);
    assert_eq!(case["replay_cycle"], 4);
    let first = &case["expected"];
    assert_eq!(first["code"], "E_TEST_ASSERT");
    assert_eq!(first["cycle"], 19);
    assert_eq!(first["phase"], "rising");
    assert_eq!(first["path"], "BackpressureProbe.assert[0]");
    let location = &first["location"];
    assert_eq!(location["module"], instance["top"]);
    assert_eq!(location["line"], 26);
    assert_eq!(location["column"], 5);
    assert_eq!(location["byte_start"], 762);
    assert_eq!(location["byte_end"], 854);
    assert_eq!(case["stimulus"].as_array().unwrap().len(), 4);
    let legacy = run(&p, &["--replay", "legacy_test.json", "--minimize"]);
    let both = run(
        &p,
        &[
            "--replay",
            "raw_test.json",
            "--minimize",
            "--case-out",
            "case_test.json",
        ],
    );
    assert_eq!(legacy, both);
    let legacy = fs::read(p.0.join("legacy_test.json")).unwrap();
    assert_eq!(legacy.len(), 200);
    assert_eq!(legacy, fs::read(p.0.join("raw_test.json")).unwrap());
    assert_eq!(read(&p, "raw_test.json"), case["stimulus"]);
    assert_eq!(original, fs::read(p.0.join("case_test.json")).unwrap());
    assert_eq!(original, {
        let other = fixture();
        capture(&other);
        fs::read(other.0.join("case_test.json")).unwrap()
    });
}

#[test]
fn identical_four_step_stimuli_have_distinct_pass_and_failure_cases() {
    let p = fixture();
    let mut plan: Value = serde_json::from_str(PLAN).unwrap();
    plan["steps"] = json!([
        {"drive":{"active":0,"ready":1},"ticks":2},
        {"drive":{"active":1,"ready":0}},
        {"drive":{"ready":0}}
    ]);
    p.write("plan_test.json", &plan.to_string());
    let failed = capture(&p);
    plan.as_object_mut().unwrap().remove("params");
    p.write("plan_test.json", &plan.to_string());
    success(&run(&p, &["--case-out", "pass_test.json"]));
    let passed = read(&p, "pass_test.json");
    assert_eq!(failed["kind"], "assertion");
    assert_eq!(passed["kind"], "pass");
    assert_eq!(passed["expected"], Value::Null);
    assert_eq!(passed["replay_cycle"], Value::Null);
    assert_eq!(passed["stimulus"], failed["stimulus"]);
    assert_eq!(passed["instance"]["parameters"], json!({"INJECT":false}));
    assert_eq!(passed["instance"]["defaulted"], json!(["INJECT"]));
    assert_ne!(passed["instance_sha256"], failed["instance_sha256"]);
    assert_ne!(passed["sha256"], failed["sha256"]);
    replay::playback(&p, &[], "reproduced");
    fs::copy(p.0.join("pass_test.json"), p.0.join("case_test.json")).unwrap();
    let result = replay::playback(&p, &[], "passed");
    assert_eq!(result["expected"], Value::Null);
    assert_eq!(result["observed"], Value::Null);
}

#[test]
fn exact_width_four_state_bits_and_dependent_parameter_defaults_survive_capture() {
    let p = TestProject::new();
    p.write(
        "dut_test.syl",
        "cell Echo<W:nat=7,N:nat=W+1>(i:in UInt<N>)->q:UInt<N>{q:=i}",
    );
    p.write(
        "plan_test.json",
        &json!({"schema_version":1,"top":"Echo","params":{"W":3},
        "steps":[{"drive":{"i":"10xz"},"expect":{"q":"00zz"}}]})
        .to_string(),
    );
    let out = run(&p, &["--case-out", "case_test.json"]);
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert_eq!(
        report(&out)["diagnostics"][0]["code"],
        "E_TEST_EXPECT",
        "{out:?}"
    );
    let case = read(&p, "case_test.json");
    assert_eq!(case["kind"], "mismatch");
    assert_eq!(case["expected"]["phase"], "post");
    assert_eq!(case["expected"]["expected"], "00zz");
    assert_eq!(case["expected"]["observed"], "10xz");
    assert_eq!(case["replay_cycle"], 0);
    assert_eq!(case["instance"]["parameters"], json!({"W":"3","N":"4"}));
    assert_eq!(case["instance"]["defaulted"], json!(["N"]));
    let result = replay::playback(&p, &["--param", "N=4"], "reproduced");
    assert_eq!(result["observed"]["expected"], "00zz");
    assert_eq!(result["observed"]["observed"], "10xz");
    assert_eq!(result["observed"]["phase"], "post");
    assert_eq!(result["observed"]["cycle"], 0);
    replay::playback(&p, &["--param", "N=3"], "input_mismatch");
}

#[test]
fn plan_only_keeps_exact_plan_seed_and_sample_phase_without_claiming_a_replay_cycle() {
    let p = TestProject::new();
    p.write(
        "dut_test.syl",
        "cell Top(clk:in Clock,valid:in Bit)->ready:Bit{ready:=0}",
    );
    let text = r#"{"schema_version":1,"top":"Top","clocks":{"clk":{"period":1}},
        "steps":[{"drive":{"valid":1},"handshake":{"clock":"clk","valid":"valid","ready":"ready","timeout":3}}]}"#;
    p.write("plan_test.json", text);
    let out = run(
        &p,
        &[
            "--case-out",
            "case_test.json",
            "--seed",
            "18446744073709551615",
        ],
    );
    assert_eq!(
        report(&out)["diagnostics"][0]["code"],
        "E_TEST_TIMEOUT",
        "{out:?}"
    );
    let doc = read(&p, "case_test.json");
    assert_eq!(doc["seed"], u64::MAX);
    assert_eq!(doc["kind"], "plan_only");
    assert_eq!(doc["plan_json"], text);
    assert_eq!(doc["expected"]["phase"], "post");
    assert_eq!(doc["expected"]["cycle"], 3);
    assert_eq!(doc["replay_cycle"], Value::Null);
    let result = replay::playback(&p, &["--vcd", "untouched_test.vcd"], "unreplayable");
    let help = result["message"].as_str().unwrap();
    assert!(help.contains("plan_json"));
    assert!(help.contains("--seed 18446744073709551615"));
    assert_eq!(result["observed"], Value::Null);
    assert!(!p.0.join("untouched_test.vcd").exists());
    p.write("plan_test.json", doc["plan_json"].as_str().unwrap());
    let rerun = run(&p, &["--seed", &doc["seed"].to_string()]);
    assert_eq!(report(&rerun)["diagnostics"][0]["code"], "E_TEST_TIMEOUT");
}

#[test]
fn case_destinations_preflight_with_all_plan_inputs_and_conditional_siblings() {
    let p = fixture();
    let old = p.write("old_test.json", "untouched");
    fs::hard_link(&old, p.0.join("alias_test.json")).unwrap();
    fs::hard_link(p.0.join("plan_test.json"), p.0.join("plan_alias_test.json")).unwrap();
    for path in [
        "old_test.json",
        "alias_test.json",
        "plan_test.json",
        "plan_alias_test.json",
        "dut_test.syl",
        "wave_test.vcd",
    ] {
        let out = run(
            &p,
            &[
                "--replay",
                "old_test.json",
                "--case-out",
                path,
                "--failure-vcd",
                "wave_test.vcd",
            ],
        );
        failure(&out);
        assert_eq!(report(&out)["diagnostics"][0]["code"], "E_CLI");
        assert_eq!(fs::read_to_string(&old).unwrap(), "untouched");
        assert_eq!(
            fs::read_to_string(p.0.join("plan_test.json")).unwrap(),
            PLAN
        );
        assert_eq!(fs::read_to_string(p.0.join("dut_test.syl")).unwrap(), DUT);
        assert!(!p.0.join("wave_test.vcd").exists());
    }
    let mut fixed: Value = serde_json::from_str(PLAN).unwrap();
    fixed["params"]["INJECT"] = json!(false);
    p.write("plan_test.json", &fixed.to_string());
    success(&run(&p, &[]));
    let out = run(
        &p,
        &[
            "--case-out",
            "alias_test.json",
            "--failure-vcd",
            "old_test.json",
        ],
    );
    failure(&out);
    assert_eq!(report(&out)["diagnostics"][0]["code"], "E_CLI");
    assert_eq!(fs::read_to_string(&old).unwrap(), "untouched");
}
