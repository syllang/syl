use super::*;

const REGISTER: &str = r#"
cell Top(clk: in Clock, rst: in Reset, d: in UInt<3>, en: in Bit) -> q: UInt<3> {
    reg held: UInt<3> reset(rst, 0)
    next held := d
    q := held
}
"#;

fn properties(p: &Project, entries: Value) {
    let doc = json!({"schema_version":1, "properties":entries});
    p.write("props_test.json", &doc.to_string());
}

fn job(p: &Project, mode: &str, dir: &str, extra: &[&str]) -> Output {
    p.command(&[
        mode,
        "--top",
        "Top",
        "--properties",
        "props_test.json",
        "--out-dir",
        dir,
    ])
    .args(extra)
    .output()
    .unwrap()
}

#[test]
fn prove_and_cover_without_any_source_assertions() {
    if !tools_available() {
        return;
    }
    let p = Project::new(REGISTER);
    let assertion = json!({"kind":"assert","name":"delay","enable":{"port":"en"},
        "expr":{"eq":[{"port":"q"},{"past":{"port":"d"}}]}});
    properties(&p, json!([assertion]));
    let proof = result(&job(&p, "prove", "proof", &[]), "proved", true);
    assert_eq!(proof["assertions"], json!(["property.delay"]));
    assert_eq!(proof["properties"]["properties"][0], assertion);
    result(&job(&p, "prove", "bounded", &["--bmc"]), "bounded", true);
    properties(
        &p,
        json!([assertion,{"name":"hit","kind":"cover",
        "expr":{"eq":[{"port":"q"},{"bits":"101"}]}}]),
    );
    let covered = result(&job(&p, "cover", "cover", &[]), "covered", true);
    assert_eq!(covered["goal"], json!({"kind":"property","name":"hit"}));
    assert_eq!(covered["cover_cycle"], 3);
}

#[test]
fn host_assertion_checks_the_sampled_edge_and_replays_without_solver() {
    if !tools_available() {
        return;
    }
    let p = Project::new(REGISTER);
    properties(
        &p,
        json!([
            {"kind":"assume","name":"push","expr":{"port":"en"}},
            {"kind":"assert","name":"delay","expr":{"eq":[{"port":"q"},{"past":{"port":"d"}}]}},
            {"kind":"assert","name":"wrong","enable":{"port":"en"},
             "expr":{"neq":[{"port":"q"},{"past":{"port":"d"}}]}}
        ]),
    );
    let actual = result(&job(&p, "prove", "bad", &["--bmc"]), "failed", false);
    let replay = &actual["native_replay"];
    assert_eq!(replay["status"], "reproduced", "{actual}");
    assert_eq!(replay["failure"]["cycle"], 3);
    assert_eq!(replay["failure"]["path"], "property.wrong");
    fs::remove_file(p.0.path().join("props_test.json")).unwrap();
    let rerun = || {
        p.command(&[
            "replay",
            "--top",
            "Top",
            "--witness",
            "bad/counterexample.json",
            "--vcd",
            "replayed_test.vcd",
        ])
        .env("PATH", p.0.path())
        .output()
        .unwrap()
    };
    let reproduced = result(&rerun(), "reproduced", true);
    assert_eq!(reproduced["failure"], replay["failure"]);
    assert!(p.read("replayed_test.vcd").contains("$enddefinitions"));
    fs::remove_file(p.0.path().join("replayed_test.vcd")).unwrap();
    let case: Value = serde_json::from_str(&p.read("bad/counterexample.json")).unwrap();
    let canonical = p.read("bad/properties.json");
    let failure = &case["expected"];
    assert_eq!(failure["module"], "properties.json");
    let start = failure["byte_start"].as_u64().unwrap() as usize;
    let end = failure["byte_end"].as_u64().unwrap() as usize;
    assert_eq!(
        serde_json::from_str::<Value>(&canonical[start..end]).unwrap(),
        case["properties"]["properties"][2]
    );
    assert_eq!(failure["properties_sha256"], actual["properties_sha256"]);
    let corrupt = |path: &str, value: Value, status: &str| {
        let mut altered = case.clone();
        *altered.pointer_mut(path).unwrap() = value;
        p.write("bad/counterexample.json", &altered.to_string());
        let r = result(&rerun(), status, false);
        assert!(!p.0.path().join("replayed_test.vcd").exists());
        r
    };
    corrupt(
        "/properties/properties/2/expr",
        json!({"bits":"0"}),
        "invalid",
    );
    corrupt("/properties/properties/0/name", json!("new"), "invalid");
    corrupt("/properties", Value::Null, "invalid");
    corrupt("/expected/properties_sha256", Value::Null, "invalid");
    corrupt("/expected/path", json!("property.delay"), "mismatch");
    corrupt("/expected/byte_start", json!(0), "mismatch");
    corrupt("/expected/cycle", json!(2), "mismatch");
    let width = case["witness"]["steps"][1]["bits"].as_str().unwrap().len();
    let r = corrupt(
        "/witness/steps/1/bits",
        "0".repeat(width).into(),
        "mismatch",
    );
    assert!(
        r["message"]
            .as_str()
            .unwrap()
            .contains("assumption property.push"),
        "{r}"
    );
}

fn reject(p: &Project, mode: &str, extra: &[&str], expected: &str) {
    let out = job(p, mode, "invalid", extra);
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    let diagnostic = &report(&out)["diagnostics"][0];
    assert_eq!(diagnostic["code"], "E_FORMAL", "{out:?}");
    assert!(
        diagnostic["message"].as_str().unwrap().contains(expected),
        "{out:?}"
    );
    assert!(!p.0.path().join("invalid").exists());
}

#[test]
fn strict_closed_json_before_creating_a_job() {
    let p = Project::new(REGISTER);
    for malformed in [
        r#"[1,[{"name":"p","kind":"assert","expr":{"port":"en"}}]]"#,
        r#"{"schema_version":1,"properties":[["p","assert",{"port":"en"}]]}"#,
        r#"{"schema_version":1,"properties":[{"name":"p","name":"q","kind":"assert","expr":{"port":"en"}}]}"#,
        r#"{"schema_version":1,"properties":[{"name":"p","kind":"assert","expr":{"bits":"1","bits":"0"}}]}"#,
        r#"{"schema_version":1,"properties":[{"name":"p","kind":"assert","expr":{"port":"en"},"enable":null}]}"#,
        r#"{"schema_version":1,"properties":[{"name":"p","kind":"assert","expr":{"bits":"1"},"raw":"assert (en)"}]}"#,
        r#"{"schema_version":1,"properties":[{"name":"p","kind":"assert","expr":{"bits":"1"}}],"sv":""}"#,
        r#"{"schema_version":1,"properties":[{"name":"p","kind":{"assert":null},"expr":{"bits":"1"}}]}"#,
    ] {
        p.write("props_test.json", malformed);
        reject(&p, "prove", &[], "props_test.json");
    }
    for expr in [
        json!("assert(1)"),
        json!({"raw":"1"}),
        json!({"port":"en","bits":"0"}),
        json!({"eq":[{"bits":"1"}]}),
        json!({"or":[{"bits":"0"},{"bits":"1"},{"bits":"0"}]}),
        json!({"not":[{"port":"en"}]}),
        json!({"bits":true}),
    ] {
        properties(&p, json!([{"name":"p","kind":"assert","expr":expr}]));
        reject(&p, "prove", &[], "props_test.json");
    }
}

#[test]
fn bounded_identifiers_expressions_widths_and_direction() {
    let p = Project::new(REGISTER);
    let a = json!({"name":"p","kind":"assert","expr":{"port":"en"}});
    for invalid in ["", "3x", "µ", "x); assume(0", "a.b", &"x".repeat(65)] {
        let mut prop = a.clone();
        prop["name"] = invalid.into();
        properties(&p, json!([prop]));
        reject(&p, "prove", &[], "identifier");
    }
    properties(&p, json!([a, a]));
    reject(&p, "prove", &[], "unique");
    for (expr, msg) in [
        (json!({"port":"x || 1"}), "unknown top port"),
        (json!({"port":"clk"}), "clock or reset"),
        (json!({"past":{"port":"rst"}}), "clock or reset"),
        (
            json!({"past":{"not":{"past":{"port":"en"}}}}),
            "nested past",
        ),
        (json!({"bits":"x"}), "binary string"),
        (json!({"bits":""}), "1..4096"),
        (json!({"bits":"0".repeat(4097)}), "1..4096"),
        (json!({"port":"d"}), "single-bit"),
        (json!({"and":[{"port":"en"},{"port":"d"}]}), "single-bit"),
        (json!({"neq":[{"port":"q"},{"bits":"01"}]}), "equal widths"),
        (
            (0..32).fold(json!({"bits":"0"}), |v, _| json!({"not":v})),
            "32 levels",
        ),
        (
            (0..10).fold(json!({"bits":"0"}), |v, _| json!({"and":[v,v]})),
            "1024",
        ),
    ] {
        properties(&p, json!([{"name":"p","kind":"assert","expr":expr}]));
        reject(&p, "prove", &[], msg);
    }
    for prop in [
        json!({"name":"a","kind":"assume","expr":{"eq":[{"port":"q"},{"port":"d"}]}}),
        json!({"name":"a","kind":"assume","expr":{"port":"en"},"enable":{"past":{"port":"q"}}}),
    ] {
        properties(&p, json!([a, prop]));
        reject(&p, "prove", &[], "only inputs");
    }
    properties(
        &p,
        json!([{"name":"a","kind":"assert","expr":{"bits":"1"},"enable":{"port":"q"}}]),
    );
    reject(&p, "prove", &[], "single-bit");
    properties(&p, json!(vec![a; 65]));
    reject(&p, "prove", &[], "1..64");
    properties(&p, json!([]));
    reject(&p, "prove", &[], "1..64");
    p.write("props_test.json", &" ".repeat(65537));
    reject(&p, "prove", &[], "64 KiB");
}

#[test]
fn require_one_cover_or_at_least_one_assertion_and_enough_cycles() {
    let p = Project::new(SIMPLE);
    let cover = json!({"name":"one","kind":"cover","expr":{"port":"a"}});
    properties(&p, json!([cover]));
    reject(&p, "prove", &[], "cover mode");
    reject(&p, "cover", &["--goal", "y"], "only goal");
    properties(
        &p,
        json!([cover,{"name":"two","kind":"cover","expr":{"port":"y"}}]),
    );
    reject(&p, "cover", &[], "one named cover");
    properties(
        &p,
        json!([{"name":"a","kind":"assert","expr":{"past":{"port":"y"}}}]),
    );
    reject(&p, "prove", &["--depth", "2"], "two cycles");
    reject(&p, "cover", &[], "exactly one goal");
    let p = Project::new(REGISTER);
    properties(
        &p,
        json!([{"name":"a","kind":"assume","expr":{"port":"en"}}]),
    );
    reject(&p, "prove", &[], "no instantiated");
}

#[test]
fn constraints_restrict_existing_goals_and_contradictions_are_not_proofs() {
    if !tools_available() {
        return;
    }
    let p = Project::new(SIMPLE);
    let high = json!({"name":"high","kind":"assume","expr":{"port":"a"}});
    let low = json!({"name":"low","kind":"assume","expr":{"not":{"port":"a"}}});
    properties(&p, json!([high]));
    result(&job(&p, "cover", "hit", &["--goal", "y"]), "covered", true);
    properties(&p, json!([low]));
    result(
        &job(&p, "cover", "miss", &["--goal", "y"]),
        "unreached",
        false,
    );
    properties(&p, json!([low, high]));
    result(&job(&p, "prove", "contra", &["--bmc"]), "error", false);
}

#[test]
fn cover_retains_the_earlier_failure_even_when_the_goal_is_reached() {
    if !tools_available() {
        return;
    }
    let p = Project::new(REGISTER);
    properties(
        &p,
        json!([
            {"kind":"assert","name":"wrong","expr":{"neq":[{"port":"q"},{"bits":"000"}]}},
            {"kind":"cover","name":"later","expr":{"eq":[{"port":"q"},{"bits":"011"}]}}
        ]),
    );
    let r = result(&job(&p, "cover", "bad", &[]), "failed", false);
    assert_eq!(r["cover_cycle"], 3);
    assert_eq!(r["native_replay"]["failure"]["cycle"], 2, "{r}");
    assert_eq!(r["native_replay"]["failure"]["path"], "property.wrong");
}

#[test]
fn symbolic_initial_state_cannot_reproduce_a_host_failure() {
    if !tools_available() {
        return;
    }
    let p = Project::new(
        r#"
        cell Top(clk: in Clock, en: in Bit) -> q: Bit {
            reg held: Bit
            next held := en
            q := held
        }
    "#,
    );
    properties(
        &p,
        json!([{"name":"known","kind":"assert","expr":{"port":"q"}}]),
    );
    let r = result(&job(&p, "prove", "bad", &["--bmc"]), "failed", false);
    assert_eq!(r["native_replay"]["status"], "unavailable");
    assert!(
        r["native_replay"]["message"]
            .as_str()
            .unwrap()
            .contains("unknown"),
        "{r}"
    );
    assert!(!p.0.path().join("bad/counterexample.json").exists());
}

#[test]
fn input_assumptions_and_a_wide_literal_guard_the_failure() {
    if !tools_available() {
        return;
    }
    let p = Project::new(&REGISTER.replace("UInt<3>", "UInt<65>"));
    let word = format!("1{}1", "0".repeat(63));
    properties(
        &p,
        json!([
            {"name":"word","kind":"assume","expr":{"eq":[{"port":"d"},{"bits":word}]}},
            {"name":"go","kind":"assume","expr":{"port":"en"}},
            {"name":"wrong","kind":"assert","enable":{"past":{"port":"en"}},
             "expr":{"implies":[{"and":[{"port":"en"},{"bits":"1"}]},
               {"or":[{"not":{"port":"en"}},{"neq":[{"port":"q"},{"bits":word}]}]}]}}
        ]),
    );
    let r = result(
        &job(&p, "prove", "bad", &["--reset-cycles", "2"]),
        "failed",
        false,
    );
    let replay = &r["native_replay"];
    assert_eq!(replay["status"], "reproduced", "{r}");
    assert_eq!(replay["sampled_ports"]["q"], word);
    assert_eq!(replay["failure"]["cycle"], 4);
}

#[test]
fn earlier_dut_failure_keeps_its_source_and_binds_the_host_assumptions() {
    if !tools_available() {
        return;
    }
    let p = Project::new(&SIMPLE.replace("not (q and not q)", "not a"));
    properties(
        &p,
        json!([
            {"name":"high","kind":"assume","expr":{"port":"a"}},
            {"name":"later","kind":"assert","expr":{"not":{"past":{"port":"a"}}}}
        ]),
    );
    let r = result(&job(&p, "prove", "fault", &["--bmc"]), "failed", false);
    assert_eq!(r["assertions"], json!(["Top.assert[0]", "property.later"]));
    let failure = &r["native_replay"]["failure"];
    assert_eq!(failure["path"], "Top.assert[0]", "{r}");
    assert_eq!(failure["cycle"], 2);
    assert_eq!(failure["properties_sha256"], r["properties_sha256"]);
    let replay = || {
        p.run(&[
            "replay",
            "--top",
            "Top",
            "--witness",
            "fault/counterexample.json",
        ])
    };
    result(&replay(), "reproduced", true);
    let mut altered: Value = serde_json::from_str(&p.read("fault/counterexample.json")).unwrap();
    altered.as_object_mut().unwrap().remove("properties");
    p.write("fault/counterexample.json", &altered.to_string());
    result(&replay(), "invalid", false);
}

#[test]
fn sv_keywords_keep_their_syl_identity_across_proof_cover_and_replay() {
    if !tools_available() {
        return;
    }
    let p = Project::new(
        r#"
        cell module<parameter: nat = 3>(
            begin: in Clock, end: in Reset, input: in UInt<parameter>, wire: in Bit,
            output: out UInt<parameter>, logic: out Bit
        ) {
            reg held: UInt<parameter> reset(end, 0)
            next held := input
            output := held
            logic := wire
        }
    "#,
    );
    let run = |args: &[&str]| {
        p.command(args)
            .args(["--top", "module", "--param", "parameter=4"])
            .output()
            .unwrap()
    };
    properties(
        &p,
        json!([
            {"name":"delay","kind":"assert","enable":{"port":"wire"},
             "expr":{"eq":[{"port":"output"},{"past":{"port":"input"}}]}}
        ]),
    );
    let proof = result(
        &run(&[
            "prove",
            "--properties",
            "props_test.json",
            "--out-dir",
            "proof",
        ]),
        "proved",
        true,
    );
    assert_eq!(proof["top"], "module");
    assert_eq!(proof["parameters"]["parameter"], 4);
    assert_eq!(proof["environment"]["clock"], "begin");
    assert_eq!(proof["environment"]["synchronous_reset"]["port"], "end");
    result(&run(&["cover", "--goal", "logic"]), "covered", true);
    properties(
        &p,
        json!([{"name":"checked","kind":"assert","expr":{"port":"wire"}}]),
    );
    let failed = result(
        &run(&[
            "prove",
            "--bmc",
            "--properties",
            "props_test.json",
            "--out-dir",
            "bad",
        ]),
        "failed",
        false,
    );
    let replay = &failed["native_replay"];
    assert_eq!(replay["status"], "reproduced", "{failed}");
    assert_eq!(replay["sampled_ports"]["wire"], "0");
    assert_eq!(replay["failure"]["path"], "property.checked");
    let rerun = result(
        &run(&["replay", "--witness", "bad/counterexample.json"]),
        "reproduced",
        true,
    );
    assert_eq!(rerun["failure"], replay["failure"]);
    let stimulus: Value = serde_json::from_str(&p.read("bad/stimulus.json")).unwrap();
    assert_eq!(stimulus[0]["clocks"], json!(["begin"]));
    assert_eq!(stimulus[0]["drive"]["end"], "1");
}

#[test]
fn escape_the_complete_stream_pin_even_when_the_prefix_is_a_keyword() {
    if !tools_available() {
        return;
    }
    let p = Project::new(
        r#"
        cell Top(begin: in Clock, wire_valid: in Bit, wire_payload: in UInt<3>,
                 wire_ready: out Bit, logic_ready: in Bit,
                 logic_valid: out Bit, logic_payload: out UInt<3>) {
            wire_ready := logic_ready
            logic_valid := wire_valid
            logic_payload := wire_payload
        }
    "#,
    );
    let r = result(
        &p.run(&[
            "cover",
            "--top",
            "Top",
            "--assume-stream",
            "wire",
            "--cover-stream",
            "logic",
        ]),
        "covered",
        true,
    );
    assert_eq!(r["goal"]["stream"], "logic");
    assert_eq!(
        r["environment"]["hold_valid_and_payload_after_stall"],
        json!(["wire"])
    );
}
