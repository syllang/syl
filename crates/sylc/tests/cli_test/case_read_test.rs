use super::{replay::playback, *};

fn original(p: &TestProject) -> String {
    capture(p);
    fs::read_to_string(p.0.join("case_test.json")).unwrap()
}

// Preserve the canonical field order and update the outer checksum to test
// the validation and simulation layers independently of accidental edits.
pub(super) fn replace(text: &str, before: &str, after: &str) -> String {
    let (body, _) = text.rsplit_once(",\"sha256\":").unwrap();
    let edited = body.replacen(before, after, 1);
    assert_ne!(body, edited);
    let hash = Sha256::digest(format!("{edited}}}"));
    format!("{edited},\"sha256\":\"{hash:x}\"}}\n")
}

#[test]
fn require_the_exact_first_failure_even_in_an_internally_checksummed_document() {
    let p = fixture();
    let raw = original(&p);
    for (before, after) in [
        (r#""replay_cycle":4"#, r#""replay_cycle":5"#),
        (r#""line":26"#, r#""line":25"#),
        ("payload changed", "payload moved"),
        (r#""rising""#, r#""falling""#),
        ("assert[0]", "assert[1]"),
        (
            r#""ready":"0"},"clocks":["clk"]}]"#,
            r#""ready":"0"},"clocks":["clk"]},{"clocks":["clk"]}]"#,
        ),
    ] {
        p.write("case_test.json", &replace(&raw, before, after));
        let doc = playback(&p, &[], "different_failure");
        assert_eq!(doc["observed"]["cycle"], 4);
        assert_eq!(doc["observed"]["location"]["line"], 26);
    }
    for (before, after) in [
        (r#""active":"0""#, r#""active":"00""#),
        (r#""active":"0""#, r#""active":"X""#),
        (r#""active":"0""#, r#""payload":"00000000""#),
        (r#""clocks":["clk"]"#, r#""clocks":["clk","clk"]"#),
        (r#""rising""#, r#""finish""#),
        (
            r#""ready":"0"},"clocks":["clk"]}]"#,
            r#""ready":"0"},"clocks":["clk"]},{"clocks":["unknown"]}]"#,
        ),
    ] {
        p.write("case_test.json", &replace(&raw, before, after));
        let doc = playback(&p, &[], "invalid");
        assert!(!doc["message"].as_str().unwrap().contains("checksum"));
    }
}

#[test]
fn reject_duplicate_keys_ambiguous_shapes_missing_nullable_fields_and_corruption() {
    let p = fixture();
    let raw = original(&p);
    for (before, after) in [
        (r#""schema_version":1"#, r#""schema_version":2"#),
        (r#""seed":7"#, r#""seed":8"#),
        (r#""seed":7"#, r#""seed":7,"seed":7"#),
        (r#""seed":7"#, r#""seed":7,"surplus":7"#),
        (r#""observer":null,"#, ""),
        (r#""INJECT":true"#, r#""INJECT":true,"INJECT":true"#),
        (r#""INJECT":true"#, r#""INJECT":false"#),
        (r#""active":"0""#, r#""active":"0","active":"0""#),
        (
            r#""stimulus":[{"drive":"#,
            r#""stimulus":[[{},[],{}],{"drive":"#,
        ),
        (
            r#""location":{"module":"#,
            r#""location":{"line":26,"module":"#,
        ),
    ] {
        let edited = raw.replacen(before, after, 1);
        assert_ne!(edited, raw);
        p.write("case_test.json", &edited);
        playback(&p, &[], "invalid");
    }
    for text in ["", "[]", "{}", "[{}]", &format!("{raw}{{}}")] {
        p.write("case_test.json", text);
        playback(&p, &[], "invalid");
    }
    fs::File::create(p.0.join("case_test.json"))
        .unwrap()
        .set_len(96 * 1024 * 1024 + 1)
        .unwrap();
    let doc = playback(&p, &[], "invalid");
    assert!(doc["message"].as_str().unwrap().contains("96 MiB"));
}

#[test]
fn case_and_witness_have_distinct_selection_and_target_rules() {
    let p = fixture();
    capture(&p);
    for args in [
        &[][..],
        &["--witness", "case_test.json"],
        &["--witness", "case_test.json", "--case", "case_test.json"],
        &["--case", "case_test.json", "--instance", "case_test.json"],
        &[
            "--witness",
            "case_test.json",
            "--top",
            "BackpressureProbe",
            "--compare-source",
        ],
    ] {
        let out = p.run("", &[&["replay", "dut_test.syl"][..], args].concat());
        assert_eq!(out.status.code(), Some(2), "{out:?}");
    }
    let out = p.run(
        "",
        &[
            "replay",
            "dut_test.syl",
            "--witness",
            "case_test.json",
            "--top",
            "BackpressureProbe",
            JSON,
        ],
    );
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(report(&out)["diagnostics"][0]["code"], "E_REPLAY_INPUT");
}
