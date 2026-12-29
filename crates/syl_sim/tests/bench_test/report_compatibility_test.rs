use super::*;

// This is an external crate. Both the literal and the exhaustive pattern
// intentionally spell out the pre-observation public TestReport contract.
#[test]
fn existing_report_literals_and_exhaustive_patterns_compile() {
    let original = run(
        COUNTER,
        counter(json!([
            {"drive":{"en":1},"expect":{"count":0}}
        ])),
    );
    let TestReport {
        schema_version,
        top,
        params,
        seed,
        status,
        ticks,
        cycles,
        checks,
        assertions,
        monitors,
        scoreboards,
        coverage,
        logs,
        omitted_logs,
        failure,
        replay,
        stimulus,
    } = original;
    let rebuilt = TestReport {
        schema_version,
        top,
        params,
        seed,
        status,
        ticks,
        cycles,
        checks,
        assertions,
        monitors,
        scoreboards,
        coverage,
        logs,
        omitted_logs,
        failure,
        replay,
        stimulus,
    };
    assert_eq!(rebuilt.status, "PASS");
    assert_eq!(rebuilt.stimulus[0].expect["count"], "0000");
}

#[test]
fn optional_snapshots_preserve_verdicts_stimulus_and_failure_waveforms() {
    for expected in [0, 3] {
        let mut doc = counter(json!([
            {"drive":{"en":1},"expect":{"@state":expected}}
        ]));
        doc["observe"] = json!({"state":"q"});
        let (plan, design) = prepare(COUNTER, doc);
        let bench = plan.compile(&design).unwrap();
        let options = RunOptions::default();
        let report: TestReport = bench.run(options).unwrap();
        let observed = bench.run_observed(options, None).unwrap();
        assert_eq!(observed.report, report);
        assert_eq!(observed.observations["state"].value, "0000");
        assert_eq!(report.failure.is_some(), expected != 0);
        assert!(report.replay.is_none());
        assert!(
            serde_json::to_value(&report)
                .unwrap()
                .get("observations")
                .is_none()
        );

        let (mut before, mut after) = (Vec::new(), Vec::new());
        let original: TestReport = bench.run_with_failure_vcd(options, &mut before).unwrap();
        let captured = bench.run_observed(options, Some(&mut after)).unwrap();
        assert_eq!(original, captured.report);
        assert_eq!(observed.observations, captured.observations);
        assert_eq!(before, after);
        assert_eq!(after.is_empty(), expected == 0);
    }
}

#[test]
fn an_empty_observation_map_preserves_the_original_json_bytes() {
    let doc = counter(json!([{"drive":{"en":1},"expect":{"count":0}}]));
    let (plan, design) = prepare(COUNTER, doc);
    let bench = plan.compile(&design).unwrap();
    let ordinary = bench.run(capture()).unwrap();
    let observed = bench.run_observed(capture(), None).unwrap();
    assert!(observed.observations.is_empty());
    assert_eq!(
        serde_json::to_vec(&observed).unwrap(),
        serde_json::to_vec(&ordinary).unwrap()
    );
}
