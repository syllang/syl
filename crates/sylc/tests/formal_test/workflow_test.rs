//! One design exercises the production standard library, native scheduling,
//! solver witnesses, and a separately implemented queue reference.
use super::*;

fn fixture() -> Project {
    let p = Project::with_skid(include_str!("workflow_test/stream_test.syl"));
    for name in ["golden", "fault"] {
        p.write(
            &format!("{name}/contract.syl"),
            include_str!("../../../../examples/std/contract.syl"),
        );
    }
    p.write(
        "plan_test.json",
        include_str!("workflow_test/plan_test.json"),
    );
    p.write("queue_test.py", include_str!("workflow_test/queue_test.py"));
    p
}

fn simulate(p: &Project, variant: &str, trace: &str, reference: bool) -> Output {
    let mut cli = Command::new(env!("CARGO_BIN_EXE_sylc"));
    cli.current_dir(p.0.path()).args([
        "sim",
        "src/design_test.syl",
        "--top",
        "Checked",
        "--std-root",
        variant,
        "--stimulus",
        trace,
        "--diagnostics-format",
        "json",
    ]);
    if reference {
        cli.args(["--reference-model", "queue_test.py"]);
    }
    cli.output().unwrap()
}

fn check_counterexample(p: &Project, trace: &str) {
    let clean = simulate(p, "golden", trace, true);
    assert!(clean.status.success(), "{clean:?}");
    assert!(String::from_utf8_lossy(&clean.stdout).contains("reference samples=12"));

    // The output already differs after the third rising edge. The clocked
    // assertion observes that value at the following sampling edge.
    for (reference, cycle, cause) in [
        (
            true,
            "cycle 3,",
            "reference mismatch at Checked.down_payload: expected 01010101, observed 10101010",
        ),
        (false, "cycle 4,", "Stream payload changed during stall"),
    ] {
        let bad = simulate(p, "fault", trace, reference);
        assert_eq!(bad.status.code(), Some(1), "{bad:?}");
        let d = &report(&bad)["diagnostics"][0];
        assert_eq!(d["code"], "E_SIM");
        let message = d["message"].as_str().unwrap();
        assert!(message.contains(cycle) && message.contains(cause), "{d}");
    }
}

#[test]
fn scheduled_scoreboard_reduces_a_stall_overwrite_to_four_edges() {
    let p = fixture();
    let run = |variant| {
        p.run(&[
            "test",
            "--std-root",
            variant,
            "--plan",
            "plan_test.json",
            "--replay",
            "trace_test.json",
            "--minimize",
            "--failure-vcd",
            "failure_test.vcd",
        ])
    };
    let golden = result(&run("golden"), "PASS", true);
    assert_eq!(golden["scoreboards"]["words"]["matched"], 32);
    assert_eq!(golden["coverage"]["moved"]["hits"], 32);
    assert!(golden["coverage"]["stalled"]["hits"].as_u64().unwrap() >= 2);
    assert!(!p.0.path().join("failure_test.vcd").exists());
    let replay = simulate(&p, "golden", "trace_test.json", true);
    assert!(replay.status.success(), "{replay:?}");

    let bad = result(&run("fault"), "FAIL", false);
    assert_eq!(bad["failure"]["code"], "E_TEST_ASSERT");
    assert_eq!(bad["failure"]["cycle"], 10);
    assert_eq!(bad["replay"]["kind"], "assertion");
    assert_eq!(bad["replay"]["cycle"], 4);
    assert_eq!(bad["replay"]["steps"], 4);
    assert!(!bad["replay"]["budget_exhausted"].as_bool().unwrap());
    assert!(p.read("failure_test.vcd").contains("#10\n"));
    check_counterexample(&p, "trace_test.json");
}

#[test]
fn proof_cover_and_witness_use_the_same_contract_as_the_reference_model() {
    if !tools_available() {
        return;
    }
    let p = fixture();
    let run = |variant: &str, args: &[&str]| {
        p.command(args)
            .args(["--top", "Checked", "--std-root", variant])
            .output()
            .unwrap()
    };
    result(&run("golden", &["prove", "--depth", "8"]), "proved", true);
    let goal = run(
        "golden",
        &["cover", "--cover-stream", "down", "--depth", "8"],
    );
    assert_eq!(result(&goal, "covered", true)["cover_cycle"], 4);

    let bad = run(
        "fault",
        &["prove", "--bmc", "--depth", "8", "--out-dir", "bmc"],
    );
    let bmc = result(&bad, "failed", false);
    assert_eq!(bmc["native_replay"]["status"], "reproduced");
    assert_eq!(bmc["native_replay"]["failure"]["cycle"], 4);
    let args = [
        "replay",
        "--witness",
        "bmc/counterexample.json",
        "--stimulus-out",
        "witness_test.json",
    ];
    let replay = result(&run("fault", &args), "reproduced", true);
    assert_eq!(replay["failure"], bmc["native_replay"]["failure"]);
    check_counterexample(&p, "witness_test.json");
    result(&run("golden", &args), "mismatch", false);
}
