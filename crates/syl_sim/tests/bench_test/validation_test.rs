use super::*;

#[test]
fn strict_json_shapes_reject_positional_records_nulls_typos_and_duplicates() {
    for (text, needle) in [
        (
            r#"{"schema_version":2,"top":"T","steps":[{}]}"#,
            "schema_version",
        ),
        (r#"{"schema_version":1,"top":"T","steps":[]}"#, "steps"),
        (r#"{"schema_version":1,"top":" ","steps":[{}]}"#, "top"),
        (
            r#"{"schema_version":1,"top":"T","top":"U","steps":[{}]}"#,
            "duplicate field",
        ),
        (
            r#"{"schema_version":1,"top":"T","steps":[{"drive":{"i":0,"i":1}}]}"#,
            "duplicate name",
        ),
        (
            r#"{"schema_version":1,"top":"T","steps":[{"ticks":null}]}"#,
            "null",
        ),
        (
            r#"{"schema_version":1,"top":"T","steps":[{"wait":null}]}"#,
            "null",
        ),
        (
            r#"{"schema_version":1,"top":"T","steps":[{"counts":1}]}"#,
            "unknown field",
        ),
        (
            r#"{"schema_version":1,"top":"T","steps":[{"drive":{"i":-1}}]}"#,
            "unsigned integer",
        ),
        (
            r#"{"schema_version":1,"top":"T","steps":[{"drive":{"i":0.5}}]}"#,
            "unsigned integer",
        ),
        (
            r#"{"schema_version":1,"top":"T","clocks":{"x":[1,0]},"steps":[{}]}"#,
            "object",
        ),
        (r#"{"schema_version":1,"top":"T","steps":[[]]}"#, "object"),
        (r#"[1,"T",{},0,{},{},[]]"#, "object"),
    ] {
        let err = TestPlan::parse(text.as_bytes()).unwrap_err();
        assert!(err.to_string().contains(needle), "{text} -> {err}");
    }
    let bytes = vec![b' '; syl_sim::bench::MAX_PLAN_BYTES + 1];
    assert!(
        TestPlan::parse(&bytes)
            .unwrap_err()
            .message
            .contains("bytes")
    );
}

#[test]
fn invalid_steps_are_rejected_before_any_execution() {
    let output = fixture::compile(&[("bench", COUNTER)]);
    let design = SimDesign::lower(&output, "Counter", &Default::default()).unwrap();
    for (step, needle) in [
        (json!({}), "empty step"),
        (json!({"expect":{"junk":1}}), "unknown top port"),
        (json!({"expect":{"count":16}}), "does not fit"),
        (json!({"expect":{"count":true}}), "one-bit"),
        (json!({"expect":{"count":"00000"}}), "exactly 4"),
        (json!({"expect":{"count":"bad!"}}), "binary digit"),
        (json!({"expect":{"en":1}}), "DUT output"),
        (json!({"drive":{"count":1}}), "cannot drive"),
        (json!({"drive":{"clk":0}}), "scheduled driver"),
        (
            json!({"random":{"rst":{"min":0,"max":1}}}),
            "scheduled driver",
        ),
        (
            json!({"drive":{"en":1},"random":{"en":{"min":0,"max":1}}}),
            "conflicting",
        ),
        (json!({"random":{"en":{"min":1,"max":0}}}), "min <= max"),
        (json!({"random":{"en":{"min":1,"max":2}}}), "min <= max"),
        (json!({"ticks":0}), "positive"),
        (json!({"repeat":0,"ticks":1}), "positive"),
        (json!({"ticks":2,"repeat":u64::MAX}), "1000000"),
        (json!({"ticks":1_000_000}), "1000000"),
        (
            json!({"ticks":2,"wait":{"until":{"count":0},"timeout":1}}),
            "mutually exclusive",
        ),
        (
            json!({"wait":{"until":{},"timeout":1}}),
            "at least one output",
        ),
        (
            json!({"wait":{"until":{"count":0},"timeout":0}}),
            "positive",
        ),
        (
            json!({"handshake":{"clock":"bad","valid":"en","ready":"count","timeout":1}}),
            "unknown scheduled clock",
        ),
        (
            json!({"handshake":{"clock":"clk","valid":"rst","ready":"en","timeout":1}}),
            "cannot be a handshake signal",
        ),
        (
            json!({"handshake":{"clock":"clk","valid":"en","ready":"count","timeout":1}}),
            "one-bit",
        ),
        (
            json!({"handshake":{"clock":"clk","valid":"en","ready":"en","timeout":1}}),
            "opposite",
        ),
    ] {
        let doc = counter(json!([{"drive":{"en":1},"expect":{"count":15}},step]));
        let err = parse(&doc).compile(&design).unwrap_err();
        assert!(
            err.field.starts_with("steps[1]") && err.message.contains(needle),
            "{step} -> {err}"
        );
    }
}

#[test]
fn schedules_require_complete_ownership_specialization_and_observable_work() {
    let output = fixture::compile(&[("bench", COUNTER)]);
    let design = SimDesign::lower(&output, "Counter", &Default::default()).unwrap();
    let full = counter(json!([{"drive":{"en":1},"expect":{"count":0}}]));
    for (key, value, needle) in [
        ("clocks", json!({}), "missing clock"),
        ("clocks", json!({"clk":{"period":0}}), "period"),
        ("clocks", json!({"clk":{"period":1,"phase":1}}), "phase"),
        (
            "clocks",
            json!({"clk":{"period":2,"phase":1}}),
            "no scheduled pulse",
        ),
        ("clocks", json!({"en":{"period":1}}), "input clock"),
        ("resets", json!({"en":{"ticks":1}}), "input reset"),
        ("resets", json!({"rst":{"ticks":0}}), "reset ticks"),
        ("resets", json!({}), "undriven input rst"),
        (
            "steps",
            json!([{"expect":{"count":1}}]),
            "undriven input en",
        ),
        ("steps", json!([{"drive":{"en":1}}]), "no DUT checks"),
        ("params", json!({"W":3}), "specialization"),
        ("top", json!("Other"), "different top"),
    ] {
        let mut doc = full.clone();
        doc[key] = value;
        let err = parse(&doc).compile(&design).unwrap_err();
        assert!(err.message.contains(needle), "{doc} -> {err}");
    }
}

#[test]
fn delays_do_not_materialize_a_replay_unless_requested() {
    let output = fixture::compile(&[("bench", "cell Pass(i:in Bit)->y:Bit {y:=i}")]);
    let design = SimDesign::lower(&output, "Pass", &Default::default()).unwrap();
    let plan = |ticks| {
        parse(&json!({
            "schema_version":1,"top":"Pass","steps":[{"drive":{"i":1},"ticks":ticks,"expect":{"y":1}}]
        }))
    };
    let test = plan(10_000).compile(&design).unwrap();
    let result = test.run(Default::default()).unwrap();
    assert!(result.stimulus.is_empty());
    assert_eq!((result.ticks, result.checks), (10_000, 1));
    let test = plan(1_000_000).compile(&design).unwrap();
    assert!(test.run(capture()).unwrap_err().message.contains("replay"));
}

#[test]
fn parameters_preserve_json_types_and_full_width_without_duplicate_names() {
    let source = "cell Top<N:nat, ENABLED:bool>(i:in Bit)->y:Bit {
        if ENABLED {y:=i} else {y:=0}
    }";
    for (n, enabled) in [(0, false), (1, true), (u64::MAX, true)] {
        let params = json!({"N":n,"ENABLED":enabled});
        let result = run(
            source,
            json!({
                "schema_version":1,"top":"Top","params":params,
                "steps":[{"drive":{"i":1},"expect":{"y":enabled}}]
            }),
        );
        assert_eq!(result.status, "PASS");
        assert_eq!(serde_json::to_value(result).unwrap()["params"], params);
    }
    for params in [
        r#"{"N":1,"N":2}"#,
        r#"{"N":null}"#,
        r#"{"N":"1"}"#,
        r#"{"N":-1}"#,
        r#"{"N":0.5}"#,
        r#"{"N":18446744073709551616}"#,
        r#"{"N":{"Nat":1}}"#,
    ] {
        let doc = format!(
            r#"{{"schema_version":1,"top":"Top","params":{params},"steps":[{{"ticks":1}}]}}"#
        );
        assert!(TestPlan::parse(doc.as_bytes()).is_err(), "{doc}");
    }
}

#[test]
fn plan_selection_preserves_native_top_aliases_and_ambiguity_diagnostics() {
    use syl_hw::{ParametricHwDesign, ParametricHwModule};

    let output = fixture::compile(&[("pkg", "cell wire(x:in Bit)->y:Bit { y:=x }")]);
    for top in ["wire", "pkg.wire", "syl_wire"] {
        let plan = parse(&json!({
            "schema_version":1,"top":top,"steps":[{"drive":{"x":1},"expect":{"y":1}}]
        }));
        let design = plan.design(output.hwir().unwrap()).unwrap();
        assert_eq!(design.instances[0].source.path, top);
        assert!(
            plan.compile(&design)
                .unwrap()
                .run(capture())
                .unwrap()
                .failure
                .is_none()
        );
    }

    // One module's emitted name is another module's canonical path.
    let hw = ParametricHwDesign::new(vec![
        ParametricHwModule::new("Top", vec![], vec![], vec![])
            .with_canonical_path(vec!["pkg".into(), "Top".into()]),
        ParametricHwModule::new("other", vec![], vec![], vec![])
            .with_canonical_path(vec!["Top".into()]),
    ]);
    let plan = parse(&json!({"schema_version":1,"top":"Top","steps":[{}]}));
    let native = SimDesign::from_hwir(&hw, "Top", &Default::default()).unwrap_err();
    assert!(native.to_string().contains("pkg.Top"));
    assert_eq!(
        plan.design(&hw).unwrap_err().to_string(),
        native.to_string()
    );
}
