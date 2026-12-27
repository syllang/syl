use super::*;

fn skid_plan() -> Json {
    json!({
        "schema_version":1, "top":"SkidBuffer", "params":{"T_WIDTH":8},
        "clocks":{"clk":{"period":1}}, "resets":{"rst":{"ticks":1}},
        "steps":[
            {"drive":{"up_valid":0,"up_payload":0,"down_ready":0}},
            {"drive":{"up_valid":1,"up_payload":17}},
            {"drive":{"up_payload":34}},
            {"drive":{"up_valid":0},"expect":{"up_ready":0}},
            {"ticks":2,"drive":{"down_ready":1},"expect":{"down_valid":0}}
        ],
        "monitors":{
            "held":{"clock":"clk","when":{"rst":0,"down_valid":1,"down_ready":0},"expect":{"down_payload":17}},
            "drain":{"when":{"down_ready":1,"down_valid":1},"expect":{"down_payload":34}}
        },
        "scoreboards":{"fifo":{
            "clock":"clk","when":{"rst":false,"down_valid":true,"down_ready":true},
            "port":"down_payload","expected":[17,34]
        }},
        "coverage":{
            "transfer":{"clock":"clk","when":{"rst":0,"down_valid":1,"down_ready":1},"min_hits":2},
            "stalled":{"clock":"clk","when":{"rst":0,"down_valid":1,"down_ready":0},"min_hits":2},
            "optional":{"when":{"down_payload":77},"min_hits":0}
        }
    })
}

fn skid(doc: &Json) -> TestReport {
    let plan = parse(doc);
    let output = fixture::compile(&[
        (
            "std.stream",
            include_str!("../../../../examples/std/stream.syl"),
        ),
        (
            "std.skid",
            include_str!("../../../../examples/std/skid.syl"),
        ),
    ]);
    let design = plan.design(output.hwir().unwrap()).unwrap();
    plan.compile(&design).unwrap().run(capture()).unwrap()
}

#[test]
fn stalled_stream_uses_pre_edge_payload_and_settled_post_edge_monitors() {
    let result = skid(&skid_plan());
    assert_eq!(result.status, "PASS", "{result:?}");
    assert_eq!(result.monitors["held"], 2);
    assert_eq!(result.monitors["drain"], 1);
    assert_eq!(result.scoreboards["fifo"].matched, 2);
    assert_eq!(result.coverage["transfer"].hits, 2);
    assert_eq!(result.coverage["stalled"].hits, 2);
    assert_eq!(result.coverage["optional"].hits, 0);
    assert_eq!((result.ticks, result.cycles), (6, 6));
    // The same pulse changes the observed payload. The replay checks
    // the transfer first, then advances the clock and checks the new head.
    assert_eq!(result.stimulus.len(), 10);
    assert_eq!(result.stimulus[6].expect["down_payload"], "00010001");
    assert!(result.stimulus[6].clocks.is_empty());
    assert_eq!(result.stimulus[7].clocks, ["clk"]);
    assert_eq!(result.stimulus[7].expect["down_payload"], "00100010");
}

#[test]
fn wrong_extra_and_missing_transactions_all_fail_in_order() {
    let mut doc = skid_plan();
    for (expected, position, observed, phase, actual, next) in [
        (
            json!([34, 17]),
            0,
            1,
            "pre",
            Some("00010001"),
            Some("00100010"),
        ),
        (json!([17]), 1, 2, "pre", Some("00100010"), None),
        (json!([17, 34, 51]), 2, 2, "finish", None, Some("00110011")),
    ] {
        doc["scoreboards"]["fifo"]["expected"] = expected;
        let result = skid(&doc);
        let f = result.failure.unwrap();
        assert_eq!(f.code, "E_TEST_SCOREBOARD");
        assert_eq!(f.phase, phase);
        assert_eq!(f.transaction, Some(position));
        assert_eq!(f.observer.as_deref(), Some("fifo"));
        assert_eq!(f.observed.as_deref(), actual);
        assert_eq!(f.expected.as_deref(), next);
        assert_eq!(result.scoreboards["fifo"].observed, observed);
        assert_eq!(result.scoreboards["fifo"].matched, position);
    }
}

#[test]
fn required_bins_and_never_enabled_monitors_cannot_silently_pass() {
    let mut doc = skid_plan();
    doc["coverage"]["stalled"]["min_hits"] = json!(3);
    let result = skid(&doc);
    assert_eq!(result.coverage["stalled"].hits, 2);
    let f = result.failure.unwrap();
    assert_eq!(f.code, "E_TEST_COVERAGE");
    assert_eq!(f.observer.as_deref(), Some("stalled"));
    let mut doc = skid_plan();
    doc["monitors"]["drain"]["when"] = json!({"down_payload":99});
    let f = skid(&doc).failure.unwrap();
    assert_eq!(f.code, "E_TEST_EMPTY");
    assert_eq!(f.observer.as_deref(), Some("drain"));
    doc["monitors"]["held"]["expect"] = json!({"down_payload":34});
    let result = skid(&doc);
    let f = result.failure.unwrap();
    assert_eq!((f.code, f.phase, f.tick), ("E_TEST_MONITOR", "pre", 2));
    assert_eq!(result.cycles, 2);
    assert_eq!(
        result.stimulus.last().unwrap().expect["down_payload"],
        "00100010"
    );
}

#[test]
fn masked_unknowns_are_ignored_but_active_unknown_guards_fail_closed() {
    let src = "cell Gate(i:in Bit,z:in Bit)->y:Bit {y:=i}";
    let mut doc = json!({
        "schema_version":1,"top":"Gate",
        "steps":[{"drive":{"i":"x","z":0}},{"drive":{"i":1,"z":1}}],
        "monitors":{"g":{"when":{"y":1,"z":1},"expect":{"y":1}}},
        "coverage":{"initial":{"when":{"y":"x"}}}
    });
    let result = run(src, doc.clone());
    assert_eq!(result.status, "PASS");
    assert_eq!(result.coverage["initial"].hits, 1);
    doc["steps"][0]["drive"]["z"] = json!(1);
    let f = run(src, doc).failure.unwrap();
    assert_eq!(f.code, "E_TEST_UNKNOWN");
    assert_eq!(f.observer.as_deref(), Some("g"));
    assert_eq!(f.observed.as_deref(), Some("x"));
}

#[test]
fn coverage_can_require_output_behavior_but_stimulus_only_coverage_is_not_a_check() {
    let source = "cell Top(i:in Bit)->y:Bit {y:=i}";
    let output = fixture::compile(&[("top", source)]);
    let design = SimDesign::lower(&output, "Top", &Default::default()).unwrap();
    let mut doc = json!({
        "schema_version":1,"top":"Top","steps":[{"drive":{"i":1}}],
        "coverage":{"one":{"when":{"y":1}}}
    });
    assert_eq!(run(source, doc.clone()).status, "PASS");
    for spec in [
        json!({"when":{"i":1}}),
        json!({"when":{"y":1},"min_hits":0}),
    ] {
        doc["coverage"]["one"] = spec;
        assert!(
            parse(&doc)
                .compile(&design)
                .unwrap_err()
                .message
                .contains("no DUT checks")
        );
    }
}

#[test]
fn observer_validation_checks_all_fields_and_bounds_work() {
    let output = fixture::compile(&[("bench", COUNTER)]);
    let design = SimDesign::lower(&output, "Counter", &Default::default()).unwrap();
    for (category, spec, needle) in [
        ("monitors", json!({"m":{"expect":{}}}), "output check"),
        ("monitors", json!({"m":{"expect":{"en":1}}}), "DUT output"),
        (
            "monitors",
            json!({"m":{"expect":{"count":0},"clock":"bad"}}),
            "unknown scheduled",
        ),
        (
            "scoreboards",
            json!({"s":{"port":"count","expected":[]}}),
            "ordered values",
        ),
        (
            "scoreboards",
            json!({"s":{"port":"count","expected":[1,20]}}),
            "does not fit",
        ),
        (
            "scoreboards",
            json!({"s":{"port":"en","expected":[1]}}),
            "DUT output",
        ),
        (
            "coverage",
            json!({"b":{"when":{"bad":1}}}),
            "unknown top port",
        ),
        ("coverage", json!({"b":{"when":{}}}), "nonempty"),
        ("coverage", json!({"":{"when":{"en":1}}}), "observer name"),
    ] {
        let mut doc = counter(json!([{"drive":{"en":1},"expect":{"count":0}}]));
        doc[category] = spec;
        let err = parse(&doc).compile(&design).unwrap_err();
        assert!(err.message.contains(needle), "{doc} -> {err}");
    }
    let mut doc = counter(json!([{"ticks":1_000_000,"drive":{"en":1},"expect":{"count":0}}]));
    for i in 0..100 {
        doc["coverage"][format!("bin{i}")] = json!({"when":{"count":1}});
    }
    let err = parse(&doc).compile(&design).unwrap_err();
    assert!(err.message.contains("operation budget"));
    doc["monitors"]["bin0"] = json!({"expect":{"count":1}});
    assert!(
        parse(&doc)
            .compile(&design)
            .unwrap_err()
            .message
            .contains("unique")
    );
}
