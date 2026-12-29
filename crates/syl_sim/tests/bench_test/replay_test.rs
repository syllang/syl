use super::*;
use std::io;

const FAULT: &str = include_str!("../../../../examples/verification/backpressure_test.syl");
const PLAN: &[u8] = include_bytes!("../../../../examples/verification/backpressure_test.json");

fn minimize() -> RunOptions {
    RunOptions {
        minimize: true,
        ..Default::default()
    }
}

#[test]
fn seeded_backpressure_fault_shrinks_to_an_independently_verified_waveform() {
    let output = fixture::compile(&[("bench", FAULT)]);
    let plan = TestPlan::parse(PLAN).unwrap();
    let design = plan.design(output.hwir().unwrap()).unwrap();
    let bench = plan.compile(&design).unwrap();
    let original = bench.run(capture()).unwrap();
    let mut bytes = Vec::new();
    let result = bench.run_with_failure_vcd(minimize(), &mut bytes).unwrap();
    assert_eq!(result, bench.run(minimize()).unwrap());
    assert_eq!(result.failure, original.failure);
    assert_eq!(result.ticks, original.ticks);
    assert_eq!(result.failure.as_ref().unwrap().code, "E_TEST_ASSERT");
    assert!(result.coverage["stalled"].hits >= 1);
    let replay = result.replay.unwrap();
    assert_eq!(replay.kind, "assertion");
    assert_eq!(replay.original_steps, 19);
    assert_eq!(replay.original_steps, original.stimulus.len());
    assert_eq!(replay.steps, 4);
    assert_eq!(replay.cycle, Some(4));
    assert_eq!(result.failure.as_ref().unwrap().cycle, 19);
    assert!(replay.attempts > 0 && !replay.budget_exhausted);
    assert_eq!(result.stimulus[0].drive["rst"], "1");
    assert_eq!(result.stimulus[1].drive["rst"], "0");
    assert_eq!(result.stimulus[2].drive["active"], "1");
    assert_eq!(result.stimulus[2].drive["ready"], "0");
    let trace = String::from_utf8(bytes).unwrap();
    assert!(trace.contains("$scope module BackpressureProbe"));
    assert!(trace.contains("$enddefinitions $end"));
    assert!(trace.ends_with("#10\n1s0\n"), "{trace}");
}

#[test]
fn deleting_steps_preserves_the_effective_four_state_drive() {
    let output = fixture::compile(&[("bench", "cell Echo(i:in UInt<4>)->y:UInt<4>{y:=i}")]);
    let plan = parse(&json!({"schema_version":1,"top":"Echo","steps":[
        {"drive":{"i":0}},{"drive":{"i":"10xz"}},{"ticks":50},{"expect":{"y":3}}
    ]}));
    let design = plan.design(output.hwir().unwrap()).unwrap();
    let result = plan.compile(&design).unwrap().run(minimize()).unwrap();
    let replay = result.replay.unwrap();
    assert_eq!(
        (replay.kind, replay.original_steps, replay.steps),
        ("mismatch", 53, 2)
    );
    assert_eq!(result.stimulus[1].drive["i"], "10xz");
    assert_eq!(result.stimulus[1].expect["y"], "0011");
    assert_eq!(result.failure.unwrap().observed.as_deref(), Some("10xz"));
}

#[test]
fn reduction_must_preserve_the_actual_mismatch_and_stop_at_its_budget() {
    let output = fixture::compile(&[("bench", COUNTER)]);
    let mut doc = counter(json!([{"drive":{"en":1}},{"ticks":256,"expect":{"count":0}}]));
    doc["params"] = json!({"W":16});
    let plan = parse(&doc);
    let design = plan.design(output.hwir().unwrap()).unwrap();
    let result = plan.compile(&design).unwrap().run(minimize()).unwrap();
    let replay = result.replay.unwrap();
    assert_eq!(replay.kind, "mismatch");
    assert_eq!(replay.original_steps, replay.steps);
    assert_eq!(replay.attempts, 128);
    assert!(replay.budget_exhausted);
    assert_eq!(
        result.failure.unwrap().observed.as_deref(),
        Some("0000000100000000")
    );
}

#[test]
fn plan_only_failures_are_labeled_and_wait_deadlines_are_not_shortened() {
    let output = fixture::compile(&[("bench", COUNTER)]);
    for (doc, kind) in [
        (
            counter(json!([{"drive":{"en":1}},{"wait":{"until":{"count":5},"timeout":4}}])),
            "mismatch",
        ),
        (
            {
                let mut doc = counter(json!([{"drive":{"en":1},"ticks":3}]));
                doc["coverage"] = json!({"must":{"when":{"count":10}}});
                doc
            },
            "plan_only",
        ),
    ] {
        let plan = parse(&doc);
        let design = plan.design(output.hwir().unwrap()).unwrap();
        let result = plan.compile(&design).unwrap().run(minimize()).unwrap();
        assert_eq!(result.status, "FAIL");
        let replay = result.replay.unwrap();
        assert_eq!(replay.kind, kind);
        assert_eq!(replay.attempts, 0);
        assert_eq!(replay.steps, replay.original_steps);
    }
    let source = "cell Hold(clk:in Clock,rst:in Reset,i:in Bit)->ready:Bit {ready:=0 assert(i)}";
    for step in [
        json!({"handshake":{"valid":"i","ready":"ready","clock":"clk","timeout":3}}),
        json!({"drive":{"i":"x"}}),
    ] {
        let mut doc = counter(json!([{"drive":{"i":1}},step]));
        doc["top"] = json!("Hold");
        let result = run(source, doc);
        assert_eq!(result.status, "FAIL");
        assert_eq!(result.replay.unwrap().kind, "plan_only");
    }
}

#[test]
fn passing_runs_leave_vcd_untouched_and_failure_write_errors_propagate() {
    struct Broken;
    impl io::Write for Broken {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            Err(io::Error::other("unwritable trace"))
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let output = fixture::compile(&[("bench", COUNTER)]);
    let design = SimDesign::lower(&output, "Counter", &Default::default()).unwrap();
    let check = |n| parse(&counter(json!([{"drive":{"en":1},"expect":{"count":n}}])));
    let ok = check(0)
        .compile(&design)
        .unwrap()
        .run_with_failure_vcd(minimize(), &mut Broken)
        .unwrap();
    assert_eq!(ok.replay.unwrap().kind, "pass");
    let err = check(1)
        .compile(&design)
        .unwrap()
        .run_with_failure_vcd(minimize(), &mut Broken)
        .unwrap_err();
    assert!(err.message.contains("unwritable trace"));
}

#[test]
fn shrinking_revisits_pulses_after_removing_later_scoreboard_checks() {
    let output = fixture::compile(&[("bench", FAULT)]);
    let mut doc: Json = serde_json::from_slice(PLAN).unwrap();
    doc["steps"] = json!([
        {"drive":{"active":1,"ready":1},"ticks":8},
        {"drive":{"ready":0},"ticks":8}
    ]);
    doc["scoreboards"] = json!({"sent":{
        "clock":"clk","when":{"ready":1,"valid":1},"port":"payload",
        "expected":(0..32).collect::<Vec<_>>()
    }});
    let plan = parse(&doc);
    let design = plan.design(output.hwir().unwrap()).unwrap();
    let result = plan.compile(&design).unwrap().run(minimize()).unwrap();
    assert_eq!(result.failure.unwrap().cycle, 10);
    let replay = result.replay.unwrap();
    assert_eq!(replay.original_steps, 17);
    assert_eq!(replay.steps, 4);
    assert_eq!(replay.cycle, Some(3));
    assert!(!replay.budget_exhausted);
}
