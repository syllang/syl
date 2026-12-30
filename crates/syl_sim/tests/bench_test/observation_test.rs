use super::*;
use syl_sim::bench::ObservedReport;

fn observe(source: &str, doc: Json) -> ObservedReport {
    let (plan, design) = prepare(source, doc);
    plan.compile(&design)
        .unwrap()
        .run_observed(capture(), None)
        .unwrap()
}

fn counting() -> Json {
    let mut doc = counter(json!([
        {"drive":{"en":1}},
        {"wait":{"until":{"@state":2},"timeout":4},"expect":{"@state":2,"count":2}}
    ]));
    doc["observe"] = json!({"state":"Counter.q","enable":"en"});
    doc
}

#[test]
fn checks_waits_guards_and_ordered_samples_share_the_bound_signal() {
    let mut doc = counting();
    doc["scoreboards"] = json!({
        "before":{"clock":"clk","port":"@state","when":{"@enable":1},"expected":[0,1]},
        "after":{"port":"@state","expected":[0,1,2]}
    });
    doc["monitors"] = json!({
        "beforeUpdate":{"clock":"clk","when":{"rst":0,"@state":1},"expect":{"@state":1}},
        "afterUpdate":{"when":{"@state":2},"expect":{"count":2}}
    });
    doc["coverage"] = json!({"reached":{"when":{"@state":2}}});
    let outcome = observe(COUNTER, doc);
    let report = &outcome.report;
    assert_eq!(report.status, "PASS", "{report:?}");
    assert_eq!((report.ticks, report.cycles), (3, 3));
    assert_eq!(report.scoreboards["before"].matched, 2);
    assert_eq!(report.scoreboards["after"].matched, 3);
    assert_eq!(report.monitors["beforeUpdate"], 1);
    assert_eq!(report.monitors["afterUpdate"], 1);
    assert_eq!(report.coverage["reached"].hits, 1);
    assert_eq!(report.replay.as_ref().unwrap().kind, "pass");
    assert_eq!(report.stimulus.len(), 3);
    assert_eq!(report.stimulus[2].expect["count"], "0010");
    assert!(
        report
            .stimulus
            .iter()
            .all(|s| s.expect.keys().all(|k| k == "count"))
    );
    assert_eq!(
        serde_json::to_value(&outcome).unwrap()["observations"]["state"],
        json!({
            "path":"Counter.q","value":"0010","width":4,"tick":2,"cycle":3,"phase":"post"
        })
    );
}

#[test]
fn failed_observations_stay_out_of_the_portable_stimulus() {
    for (code, phase, tick, cycle, actual) in [
        ("E_TEST_EXPECT", "post", 2, 3, "0010"),
        ("E_TEST_TIMEOUT", "post", 4, 5, "0100"),
        ("E_TEST_MONITOR", "pre", 2, 2, "0001"),
        ("E_TEST_SCOREBOARD", "pre", 2, 2, "0001"),
    ] {
        let mut doc = counting();
        match code {
            "E_TEST_EXPECT" => doc["steps"][1]["expect"]["@state"] = json!(8),
            "E_TEST_TIMEOUT" => doc["steps"][1]["wait"]["until"]["@state"] = json!(8),
            "E_TEST_MONITOR" => {
                doc["monitors"] = json!({
                    "pre":{"clock":"clk","when":{"rst":0,"@state":1},"expect":{"@state":8}}
                })
            }
            _ => {
                doc["scoreboards"] =
                    json!({"queue":{"clock":"clk","port":"@state","expected":[0,8]}})
            }
        }
        let ObservedReport {
            report,
            observations,
        } = observe(COUNTER, doc);
        let f = report.failure.as_ref().unwrap();
        assert_eq!(
            (f.code, f.phase, f.tick, f.cycle),
            (code, phase, tick, cycle)
        );
        assert_eq!(f.path.as_deref(), Some("Counter.q"));
        assert_eq!(f.observed.as_deref(), Some(actual));
        assert_eq!(f.expected.as_deref(), Some("1000"));
        assert!(f.span.is_some());
        let observed = &observations["state"];
        assert_eq!(observed.phase, phase);
        assert_eq!(observed.value, actual);
        assert_eq!(observed.tick, tick);
        assert_eq!(observed.cycle, cycle);
        assert!(report.stimulus.iter().all(|s| s.expect.is_empty()));
        let replay = report.replay.unwrap();
        assert_eq!(
            (replay.kind, replay.cycle, replay.attempts),
            ("plan_only", None, 0)
        );
    }
}

#[test]
fn four_state_observations_preserve_bits_and_the_selected_specialization() {
    let source = "cell Forward<N:nat=2,>(i:in UInt<N>)->y:UInt<N> {
        signal tap:UInt<N> := i
        y:=tap
    }";
    let mut doc = json!({
        "schema_version":1,"top":"Forward","params":{"N":4},
        "observe":{"x":"tap"},
        "steps":[{"drive":{"i":"0xz1"},"expect":{"@x":"0xz1"}}]
    });
    let outcome = observe(source, doc.clone());
    assert_eq!(outcome.report.status, "PASS");
    let sample = &outcome.observations["x"];
    assert_eq!(sample.value, "0xz1");
    assert_eq!(sample.width, 4);
    doc["coverage"] = json!({"unknown":{"when":{"@x":"0001"}}});
    let f = run(source, doc).failure.unwrap();
    assert_eq!(f.code, "E_TEST_UNKNOWN");
    assert_eq!(f.path.as_deref(), Some("Forward.tap"));
    assert_eq!(f.observed.as_deref(), Some("0xz1"));
}

#[test]
fn internal_coverage_counts_but_declaring_a_probe_does_not_make_a_test() {
    let mut doc = counting();
    doc["steps"] = json!([{"drive":{"en":1},"ticks":3}]);
    let output = fixture::compile(&[("bench", COUNTER)]);
    let design = SimDesign::lower(&output, "Counter", &Default::default()).unwrap();
    for bins in [json!({}), json!({"pins":{"when":{"@enable":1}}})] {
        doc["coverage"] = bins;
        let err = parse(&doc).compile(&design).unwrap_err();
        assert!(err.message.contains("no DUT checks"), "{err}");
    }
    doc["coverage"] = json!({"two":{"when":{"@state":2}}});
    let result = run(COUNTER, doc);
    assert_eq!(result.status, "PASS");
    assert_eq!(result.checks, 1);
}

#[test]
fn validate_every_path_alias_and_role_before_running_any_steps() {
    let output = fixture::compile(&[("bench", COUNTER)]);
    let design = SimDesign::lower(&output, "Counter", &Default::default()).unwrap();
    for (key, value, at) in [
        ("observe", json!({"unused":"other.q"}), "observe.unused"),
        ("observe", json!({"a.b":"q"}), "observe.a.b"),
        ("observe", json!({"@bad":"q"}), "observe.@bad"),
        ("observe", json!({"2bad":"q"}), "observe.2bad"),
        ("clocks", json!({"@state":{"period":1}}), "clocks.@state"),
        ("resets", json!({"@state":{"ticks":1}}), "resets.@state"),
        (
            "scoreboards",
            json!({"q":{"port":"@enable","expected":[1]}}),
            "scoreboards.q",
        ),
        (
            "steps",
            json!([{"drive":{"@state":1}}]),
            "steps[0].drive.@state",
        ),
        (
            "steps",
            json!([{"random":{"@state":{"min":0,"max":1}}}]),
            "steps[0].random.@state",
        ),
        (
            "steps",
            json!([{"expect":{"@missing":0}}]),
            "steps[0].expect.@missing",
        ),
        (
            "steps",
            json!([{"expect":{"@enable":0}}]),
            "steps[0].expect.@enable",
        ),
        (
            "steps",
            json!([{"expect":{"@state":"xx"}}]),
            "steps[0].expect.@state",
        ),
        (
            "steps",
            json!([{"expect":{"Counter.q":1}}]),
            "steps[0].expect.Counter.q",
        ),
    ] {
        let mut doc = counting();
        doc[key] = value;
        let error = parse(&doc).compile(&design).unwrap_err();
        assert_eq!(error.field, at, "{error}");
    }
    let invalid =
        br#"{"schema_version":1,"top":"Counter","observe":{"s":"q","s":"en"},"steps":[{}]}"#;
    assert!(
        TestPlan::parse(invalid)
            .unwrap_err()
            .message
            .contains("duplicate name")
    );
}

#[test]
fn child_state_and_public_transactions_are_checked_in_the_same_run() {
    let output = fixture::compile(&[
        (
            "std.stream",
            include_str!("../../../../examples/std/stream.syl"),
        ),
        (
            "std.contract",
            include_str!("../../../../examples/std/contract.syl"),
        ),
        (
            "std.skid",
            include_str!("../../../../examples/std/skid.syl"),
        ),
        (
            "bench",
            include_str!("../../../../examples/formal/checked_skid.syl"),
        ),
    ]);
    let design = SimDesign::lower(&output, "CheckedSkid", &Default::default()).unwrap();
    let mut doc = json!({
        "schema_version":1, "top":"CheckedSkid",
        "clocks":{"clk":{"period":1}}, "resets":{"rst":{"ticks":1}},
        "observe":{
            "first":"CheckedSkid.buffered.head", "second":"buffered.tail",
            "full":"buffered.full","out":"down_payload"
        },
        "steps":[
            {"drive":{"up_valid":0,"up_payload":0,"down_ready":0}},
            {"drive":{"up_valid":1,"up_payload":17}},
            {"drive":{"up_payload":34},"expect":{"@first":17,"@second":34,"@full":1}},
            {"ticks":2,"drive":{"up_valid":0,"down_ready":1},"expect":{"down_valid":0}}
        ],
        "scoreboards":{"fifo":{
            "clock":"clk","when":{"down_valid":1,"down_ready":1},"port":"@out","expected":[17,34]
        }}
    });
    let simulate = |doc: &Json| {
        parse(doc)
            .compile(&design)
            .unwrap()
            .run_observed(capture(), None)
            .unwrap()
    };
    let ObservedReport {
        report,
        observations,
    } = simulate(&doc);
    assert_eq!(report.status, "PASS", "{report:?}");
    assert_eq!(observations["second"].path, "CheckedSkid.buffered.tail");
    assert_eq!(report.scoreboards["fifo"].matched, 2);
    doc["scoreboards"]["fifo"]["expected"][1] = json!(0);
    let failed = simulate(&doc).report;
    assert_eq!(failed.replay.unwrap().kind, "mismatch");
    assert_eq!(
        failed.stimulus.last().unwrap().expect["down_payload"],
        "00000000"
    );
    doc["steps"][2]["expect"]["@second"] = json!(0);
    let failed = simulate(&doc);
    assert_eq!(failed.report.replay.unwrap().kind, "plan_only");
    assert_eq!(failed.observations["first"].value, "00010001");
    assert_eq!(failed.observations["second"].value, "00100010");
    assert_eq!(failed.observations["full"].value, "1");
}
