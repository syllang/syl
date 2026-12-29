use super::*;

fn trace(p: &TestProject, json: &str, model: bool) -> Output {
    p.write("steps.json", json);
    let mut args = vec![
        "sim",
        "top.syl",
        "--top",
        "Top",
        "--stimulus",
        "steps.json",
        "--vcd",
        "trace.vcd",
        "--diagnostics-format",
        "json",
    ];
    if model {
        args.extend(["--reference-model", "echo.py"]);
    }
    p.run("", &args)
}

#[test]
fn ambiguous_or_lossy_stimulus_is_rejected_before_models_and_waveforms() {
    let p = TestProject::new();
    p.write("top.syl", "cell Top(clk:in Clock,d:in Bit) -> y:Bit {y:=d}");
    p.write("echo.py", include_str!("model_peer_test.py"));
    p.write("trace.vcd", "untouched");
    for (step, message) in [
        (r#"{"drive":{"d":1,"d":0}}"#, "duplicate port d"),
        (r#"{"expect":{"y":1,"\u0079":0}}"#, "duplicate port y"),
        (r#"{"drive":{},"drive":{}}"#, "duplicate field"),
        (r#"{"drive":{"d":"z0"}}"#, "step 1, drive.d"),
        (r#"{"expect":{"y":"0bX0"}}"#, "step 1, expect.y"),
        (r#"{"drive":{"d":2}}"#, "width 1"),
        (r#"{"expect":{"y":18446744073709551615}}"#, "width 1"),
        (r#"{"drive":{"d":"11"}}"#, "width 1"),
        (r#"{"clocks":["clk","clk"]}"#, "repeated clock clk"),
        (r#"{"clocks":["clk"],"drive":{"clk":1}}"#, "use clocks"),
        (r#"{"drive":{"y":0}}"#, "cannot drive a top output"),
        (r#"{"expect":{"missing":1}}"#, "unknown top port"),
        (r#"{"drive":{"d":"?"}}"#, "invalid binary digit"),
        (r#"[{},[],{}]"#, "expected a JSON object"),
    ] {
        let stimulus = format!(r#"[{{"drive":{{"d":0}}}},{step}]"#);
        for model in [false, true] {
            let output = trace(&p, &stimulus, model);
            failure(&output);
            let json = report(&output);
            let diag = &json["diagnostics"][0];
            assert_eq!(diag["code"], "E_SIM", "{step} {json}");
            assert!(
                diag["message"].as_str().unwrap().contains(message),
                "{step} {json}"
            );
        }
    }
    assert_eq!(
        fs::read_to_string(p.0.join("trace.vcd")).unwrap(),
        "untouched"
    );
    assert!(!p.0.join("Top.jsonl").exists());
}

#[test]
fn stimulus_preserves_leading_zeros_short_values_and_exact_four_state_bits() {
    let p = TestProject::new();
    p.write("top.syl", "cell Top(d:in UInt<65>) -> y:UInt<65> {y:=d}");
    p.write("echo.py", include_str!("model_peer_test.py"));
    let full = "1".repeat(64);
    let wide = format!("Z{full}");
    let stimuli = json!([
        {"drive":{"d":true},"expect":{"d":"1","y":1}},
        {"drive":{"d":"0b0xz"},"expect":{"y":"XZ"}},
        {"drive":{"d":u64::MAX},"expect":{"y":format!("000{full}")}},
        {"drive":{"d":wide},"expect":{"y":format!("0b00{wide}")}}
    ])
    .to_string();
    for model in [false, true] {
        let output = trace(&p, &stimuli, model);
        success(&output);
        assert!(String::from_utf8_lossy(&output.stdout).contains(&format!("y=z{full}")));
    }
}
