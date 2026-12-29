use super::*;
use syl_sim::bench::{ReplayFailure, StimulusStep, replay_stimulus};

const DUT: &str = include_str!("../../../../examples/verification/backpressure_test.syl");
const PLAN: &[u8] = include_bytes!("../../../../examples/verification/backpressure_test.json");

#[test]
fn imported_capture_stops_on_the_original_violating_edge_and_records_its_high_clock() {
    let output = fixture::compile(&[("bench", DUT)]);
    let plan = TestPlan::parse(PLAN).unwrap();
    let design = plan.design(output.hwir().unwrap()).unwrap();
    let bench = plan.compile(&design).unwrap();
    let mut original = Vec::new();
    let report = bench
        .run_with_failure_vcd(
            RunOptions {
                minimize: true,
                ..capture()
            },
            &mut original,
        )
        .unwrap();
    let serialized = serde_json::to_vec(&report.stimulus).unwrap();
    let mut steps: Vec<StimulusStep> = serde_json::from_slice(&serialized).unwrap();
    assert_eq!(steps, report.stimulus);
    steps.push(StimulusStep::default());
    let mut wave = Vec::new();
    let observed = replay_stimulus(&design, &steps, Some(&mut wave)).unwrap();
    let Some(ReplayFailure::Assertion {
        step,
        phase,
        failure,
    }) = observed
    else {
        panic!("{observed:?}")
    };
    assert_eq!((step, phase, failure.cycle), (3, "rising", 4));
    assert_eq!(failure.path, "BackpressureProbe.assert[0]");
    assert_eq!(failure.message, "payload changed under backpressure");
    assert_eq!(Some(failure.span), report.failure.unwrap().span);
    assert_eq!(wave, original);
}

#[test]
fn rejects_invalid_suffixes_before_running_or_opening_a_wave() {
    let output = fixture::compile(&[("bench", COUNTER)]);
    let design = SimDesign::lower(&output, "Counter", &Default::default()).unwrap();
    let first = json!({"drive":{"rst":"1","en":"0"},"clocks":["clk"],"expect":{"count":"1111"}});
    for tail in [
        json!({"drive":{"en":"11"}}),
        json!({"drive":{"en":"?"}}),
        json!({"drive":{"clk":"0"}}),
        json!({"drive":{"count":"0000"}}),
        json!({"expect":{"count":"1"}}),
        json!({"expect":{"rst":"1"}}),
        json!({"expect":{"absent":"0"}}),
        json!({"clocks":["en"]}),
        json!({"clocks":["clk","clk"]}),
    ] {
        let steps: Vec<StimulusStep> = serde_json::from_value(json!([first, tail])).unwrap();
        let mut wave = Vec::new();
        let error = replay_stimulus(&design, &steps, Some(&mut wave)).unwrap_err();
        assert!(error.message.contains("step 1"), "{error}");
        assert!(wave.is_empty());
    }
    assert!(replay_stimulus(&design, &[], None).is_err());
    assert!(replay_stimulus(&design, &[StimulusStep::default()], None).is_err());
}

#[test]
fn strict_step_records_preserve_unknown_bits_and_disallow_duplicate_ports() {
    for invalid in [
        r#"{"drive":{"a":"1","a":"0"}}"#,
        r#"{"expect":{"q":"1","q":"0"}}"#,
        r#"{"drive":{"a":1}}"#,
        r#"{"drive":{"a":true}}"#,
        r#"{"drive":null}"#,
        r#"{"clocks":[],"clocks":[]}"#,
        r#"{"wait":true}"#,
        r#"[{},[],{}]"#,
    ] {
        assert!(
            serde_json::from_str::<StimulusStep>(invalid).is_err(),
            "{invalid}"
        );
    }
    let output = fixture::compile(&[("bench", "cell Echo(i:in UInt<4>)->y:UInt<4>{y:=i}")]);
    let design = SimDesign::lower(&output, "Echo", &Default::default()).unwrap();
    let steps: Vec<StimulusStep> = serde_json::from_value(json!([
        {"drive":{"i":"10xz"},"expect":{"y":"10xz"}},
        {},
        {"expect":{"y":"1000"}}
    ]))
    .unwrap();
    assert_eq!(replay_stimulus(&design, &steps[..2], None).unwrap(), None);
    // A failed writer is distinct from malformed capture data.
    let mut full = std::io::Cursor::new(&mut [][..]);
    let output_error = replay_stimulus(&design, &steps, Some(&mut full)).unwrap_err();
    assert_eq!(output_error.field, "vcd");
    let observed = replay_stimulus(&design, &steps, None).unwrap().unwrap();
    let ReplayFailure::Mismatch {
        step,
        cycle,
        path,
        expected,
        observed,
        ..
    } = observed
    else {
        panic!()
    };
    assert_eq!((step, cycle), (2, 0));
    assert_eq!(path, "Echo.y");
    assert_eq!(expected, "1000");
    assert_eq!(observed, "10xz");
}

#[test]
fn indeterminate_assertions_cannot_match_a_known_failure_with_the_same_message() {
    let source = r#"cell Top(clk:in Clock,d:in Bit){assert(d,"assertion condition is unknown")}"#;
    let output = fixture::compile(&[("bench", source)]);
    let design = SimDesign::lower(&output, "Top", &Default::default()).unwrap();
    for d in ["1", "0", "x", "z"] {
        let steps: Vec<StimulusStep> =
            serde_json::from_value(json!([{"drive":{"d":d},"clocks":["clk"]}])).unwrap();
        let observed = replay_stimulus(&design, &steps, None).unwrap();
        match d {
            "1" => assert!(observed.is_none()),
            "0" => assert!(matches!(observed, Some(ReplayFailure::Assertion { .. }))),
            _ => assert!(matches!(
                observed,
                Some(ReplayFailure::Runtime { cycle: 1, .. })
            )),
        }
    }
}
