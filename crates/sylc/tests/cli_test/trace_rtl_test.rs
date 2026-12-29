use super::*;

const COUNTER: &str = include_str!("../../../../examples/mvp/counter.syl");

fn setup() -> TestProject {
    let p = TestProject::new();
    p.write("counter.syl", COUNTER);
    success(&p.run(
        "",
        &[
            "sim",
            "counter.syl",
            "--top",
            "CounterPair",
            "--param",
            "W=4",
            "--vcd",
            "native.vcd",
        ],
    ));
    p
}

fn emit(p: &TestProject, extra: &[&str]) -> Output {
    let mut args = vec!["emit", "counter.syl", "--source-map", "map.json"];
    args.extend_from_slice(extra);
    let output = p.run("", &args);
    success(&output);
    output
}

fn linked(p: &TestProject, extra: &[&str]) -> Output {
    let mut args = vec![
        "trace",
        "counter.syl",
        "--vcd",
        "native.vcd",
        "--top",
        "CounterPair",
        "--param",
        "W=4",
        "--source-map",
        "map.json",
        "--diagnostics-format",
        "json",
    ];
    args.extend_from_slice(extra);
    p.run("", &args)
}

fn trace(output: &Output) -> Value {
    success(output);
    serde_json::from_slice(&output.stdout).expect("stdout must contain one JSON trace report")
}

fn check_location(rtl: &Value, text: &str, identifier: &str) {
    let start = rtl["byte_start"].as_u64().unwrap() as usize;
    let end = rtl["byte_end"].as_u64().unwrap() as usize;
    assert_eq!(&text[start..end], identifier);
    let before = &text[..start];
    assert_eq!(rtl["range"]["start"]["line"], before.matches('\n').count());
    assert_eq!(
        rtl["range"]["start"]["character"],
        before.rsplit('\n').next().unwrap().encode_utf16().count()
    );
    assert_eq!(rtl["sha256"].as_str().unwrap().len(), 64);
}

#[test]
fn combined_split_and_stdout_maps_link_exact_generated_declarations() {
    let p = setup();
    for (args, expected_file) in [
        (
            vec!["--top", "CounterPair", "--out", "counter.sv"],
            Some("counter.sv"),
        ),
        (
            vec!["--source-comments", "--out-dir", "rtl"],
            Some("Counter.sv"),
        ),
        (vec![], None),
    ] {
        let emitted = emit(&p, &args);
        let output = linked(&p, &["--json"]);
        let data = trace(&output);
        let signals = data["signals"].as_array().unwrap();
        assert_eq!(signals.len(), 22);
        for signal in signals {
            assert!(signal["source"].is_object(), "{signal}");
            assert!(signal["rtl"].is_object(), "{signal}");
        }
        let right = signals
            .iter()
            .find(|s| s["path"] == "CounterPair.right.count")
            .unwrap();
        let left = signals
            .iter()
            .find(|s| s["path"] == "CounterPair.left.count")
            .unwrap();
        assert_eq!(right["rtl"]["path"], "CounterPair.right_inst.count");
        assert_eq!(left["rtl"]["path"], "CounterPair.left_inst.count");
        assert_eq!(right["rtl"]["range"], left["rtl"]["range"]);
        let rtl = &right["rtl"];
        let text = match expected_file {
            Some(name) => {
                let path = Path::new(rtl["file"].as_str().unwrap());
                assert!(path.is_absolute());
                assert!(path.ends_with(name), "{path:?}");
                assert!(rtl["uri"].as_str().unwrap().starts_with("file://"));
                fs::read_to_string(path).unwrap()
            }
            None => {
                assert!(rtl["uri"].is_null() && rtl["file"].is_null());
                String::from_utf8(emitted.stdout).unwrap()
            }
        };
        check_location(rtl, &text, "count");
        let human = linked(&p, &["--signal", "CounterPair.right.count"]);
        success(&human);
        let text = String::from_utf8(human.stdout).unwrap();
        assert!(text.contains("RTL CounterPair.right_inst.count"));
        assert!(text.contains("Syl file://"));
        assert!(text.contains("source digest verified"));
    }
}

#[test]
fn wrong_top_forged_and_stale_maps_are_diagnostics_before_navigation() {
    let p = setup();
    let reject = || {
        let output = linked(&p, &["--json"]);
        failure(&output);
        let diagnostic = &report(&output)["diagnostics"][0];
        assert_eq!(diagnostic["code"], "E_TRACE_MAP", "{diagnostic}");
    };
    reject();
    emit(&p, &["--top", "Counter"]);
    reject();
    emit(&p, &["--top", "CounterPair", "--out", "counter.sv"]);
    let text = fs::read_to_string(p.0.join("map.json")).unwrap();
    for field in ["schema_version", "generated", "sha256"] {
        let mut value: Value = serde_json::from_str(&text).unwrap();
        match field {
            "generated" => {
                value["modules"][0]["symbols"][0]["generated"]["start_byte"] = json!(9999)
            }
            "sha256" => value["modules"][0]["sha256"] = json!("0".repeat(64)),
            name => value[name] = json!(2),
        }
        p.write("map.json", &value.to_string());
        reject();
    }
    p.write("map.json", &text);
    // Navigation validates artifact hashes when the client opens a file. A
    // command importing a map never opens the map's generated destinations.
    p.write("counter.sv", "// drifted artifact");
    let output = linked(&p, &["--json"]);
    let data = trace(&output);
    let expected: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(
        data["signals"][0]["rtl"]["sha256"],
        expected["modules"][0]["sha256"]
    );
    let human = linked(&p, &[]);
    success(&human);
    assert!(
        String::from_utf8(human.stdout)
            .unwrap()
            .contains("Check file digests")
    );
    fs::remove_file(p.0.join("counter.sv")).unwrap();
    success(&linked(&p, &["--json"]));
    p.write("counter.syl", &format!("// changed\n{COUNTER}"));
    reject();
}

#[test]
fn nested_inplace_origins_and_unrolled_paths_match_the_generated_vcd() {
    let p = TestProject::new();
    let source = r#"// 数据路径 🐱
cell Tap(x: in Bit) -> y: Bit {
    signal temp: Bit := x
    y := temp
}
cell Control(x: in Bit) -> y: Bit {
    let inner = inplace Tap(x: x)
    y := inner
}
cell Gate(x: in Bit, y: out Bit) {
    let request = inplace Control(x: x)
    y := request
}
cell Top(d: in UInt<3>) -> y: UInt<3> {
    let slots = for i in 0..3 { place Gate(x: d[i], y: y[i]) }
}
"#
    .replace('\n', "\r\n");
    let symbolic = source
        .replace("Top(", "Top<N: nat = 3,>(")
        .replace("UInt<3>", "UInt<N>")
        .replace("0..3", "0..N");
    // An elaborated constant loop has one distinct SV instance per iteration.
    // A parametric loop retains an indexed generate scope.
    for (source, scopes) in [
        (source, vec!["gen_i_0_1_inst"]),
        (symbolic, vec!["gen_i_0[1]", "slots_i_0__inst"]),
    ] {
        p.write("nested.syl", &source);
        success(&p.run(
            "",
            &[
                "emit",
                "nested.syl",
                "--top",
                "Top",
                "--source-map",
                "map.json",
                "--out-dir",
                "RTL #1",
            ],
        ));
        let mut header = String::from("$scope module TOP $end\n$scope module Top $end\n");
        for name in &scopes {
            header.push_str(&format!("$scope module {name} $end\n"));
        }
        header.push_str("$var wire 1 ! request_inner_temp $end\n");
        header.push_str(&"$upscope $end\n".repeat(scopes.len() + 2));
        header.push_str("$enddefinitions $end\n#0 z!\n");
        p.write("generated.vcd", &header);
        let output = p.run(
            "",
            &[
                "trace",
                "nested.syl",
                "--vcd",
                "generated.vcd",
                "--top",
                "Top",
                "--source-map",
                "map.json",
                "--scope",
                "TOP",
                "--signal",
                "Top.slots[1].request.inner.temp",
                "--json",
            ],
        );
        let data = trace(&output);
        let signal = &data["signals"][0];
        assert_eq!(signal["value"], "z");
        let loc = &signal["source"];
        let start = loc["byte_start"].as_u64().unwrap() as usize;
        let end = loc["byte_end"].as_u64().unwrap() as usize;
        assert!(source[start..end].contains("temp"));
        assert_eq!(loc["range"]["start"]["line"], 2);
        let rtl = &signal["rtl"];
        assert_eq!(
            rtl["path"],
            format!("Top.{}.request_inner_temp", scopes.join("."))
        );
        assert_eq!(
            signal["vcd_path"],
            format!("TOP.{}", rtl["path"].as_str().unwrap())
        );
        assert!(rtl["uri"].as_str().unwrap().contains("RTL%20%231"));
        let text = fs::read_to_string(rtl["file"].as_str().unwrap()).unwrap();
        check_location(rtl, &text, "request_inner_temp");
    }
}

#[test]
fn false_generate_branches_use_the_actual_systemverilog_scope() {
    let p = TestProject::new();
    p.write(
        "choices.syl",
        r#"
cell Leaf(y: out Bit) { y := 1 }
cell Top<N: nat = 4, E: bool = true,>(y: out [N] Bit) {
    if E {
        let a = for i in 0..N { place Leaf(y: y[i]) }
    } else {
        let b = for j in 0..N { place Leaf(y: y[j]) }
    }
}
"#,
    );
    success(&p.run(
        "",
        &[
            "emit",
            "choices.syl",
            "--top",
            "Top",
            "--source-map",
            "map.json",
            "--out",
            "choices.sv",
        ],
    ));
    success(&p.run(
        "",
        &[
            "sim",
            "choices.syl",
            "--top",
            "Top",
            "--param",
            "E=false",
            "--vcd",
            "native.vcd",
        ],
    ));
    let output = p.run(
        "",
        &[
            "trace",
            "choices.syl",
            "--vcd",
            "native.vcd",
            "--top",
            "Top",
            "--param",
            "E=false",
            "--source-map",
            "map.json",
            "--signal",
            "Top.gen_if_0.b[2].y",
            "--json",
        ],
    );
    let data = trace(&output);
    let signal = &data["signals"][0];
    assert_eq!(signal["value"], "1");
    let path = signal["rtl"]["path"].as_str().unwrap();
    assert_eq!(path, "Top.gen_if_0_else.gen_j_0[2].b_j_0__inst.y");
    let text = fs::read_to_string(p.0.join("choices.sv")).unwrap();
    for name in ["gen_if_0_else", "gen_j_0", "b_j_0__inst"] {
        assert!(text.contains(name));
    }
}

#[test]
fn sv_keyword_escaping_leaves_usable_source_signal_and_identifier_ranges() {
    let p = TestProject::new();
    p.write(
        "counter.syl",
        r#"cell module(input: in UInt<4>) -> output: UInt<4> {
    signal wire: UInt<4> := input
    output := wire
}"#,
    );
    emit(&p, &["--top", "module", "--out", "generated.sv"]);
    // A VCD from Icarus contains the SV module name and the unescaped identifier.
    p.write(
        "generated.vcd",
        "$scope module Tb $end $scope module syl_module $end
         $var wire 4 % wire [3:0] $end
         $upscope $end $upscope $end $enddefinitions $end #0 b1010 %",
    );
    let data = trace(&p.run(
        "",
        &[
            "trace",
            "counter.syl",
            "--top",
            "module",
            "--scope",
            "Tb",
            "--source-map",
            "map.json",
            "--vcd",
            "generated.vcd",
            "--signal",
            "module.wire",
            "--json",
        ],
    ));
    let item = &data["signals"][0];
    assert_eq!(item["path"], "module.wire");
    assert_eq!(item["vcd_path"], "Tb.syl_module.wire");
    assert_eq!(item["value"], "1010");
    assert_eq!(item["source"]["range"]["start"]["line"], 1);
    assert_eq!(item["rtl"]["path"], "syl_module.wire");
    let text = fs::read_to_string(p.0.join("generated.sv")).unwrap();
    assert!(text.contains(r"\wire "));
    check_location(&item["rtl"], &text, "wire");
}

#[test]
fn query_and_difference_fields_match_the_published_trace_schema() {
    let p = setup();
    emit(&p, &["--top", "CounterPair", "--out", "counter.sv"]);
    let query = trace(&linked(
        &p,
        &["--json", "--signal", "CounterPair.sum", "--changes"],
    ));
    p.write(
        "other.vcd",
        "$timescale 1 ns $end $scope module CounterPair $end
         $var wire 4 ! sum [3:0] $end $upscope $end $enddefinitions $end #0 bz !",
    );
    let out = linked(
        &p,
        &[
            "--json",
            "--signal",
            "CounterPair.sum",
            "--compare",
            "other.vcd",
        ],
    );
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(report(&out)["diagnostics"][0]["code"], "E_TRACE_MISMATCH");
    let diff: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(diff["comparison"]["coverage"]["complete"], false);
    let schema: Value =
        serde_json::from_str(include_str!("../../../../api/trace-v1.schema.json")).unwrap();
    let defs = &schema["$defs"];
    let signal = &query["signals"][0];
    for (value, shape) in [
        (&query, &schema),
        (&query["sources"][0], &defs["file"]),
        (&query["vcd"], &defs["recording"]),
        (&query["vcd"]["provenance"], &defs["provenance"]),
        (signal, &defs["signal"]),
        (&signal["source"], &defs["source"]),
        (&signal["rtl"], &defs["rtl"]),
        (&signal["rtl"]["range"], &defs["range"]),
        (&signal["rtl"]["range"]["start"], &defs["position"]),
        (&signal["changes"][0], &defs["change"]),
        (&diff, &schema),
        (&diff["signals"][0], &defs["signal"]),
        (&diff["signals"][0]["compared"], &defs["compared"]),
        (&diff["comparison"], &defs["comparison"]),
        (&diff["comparison"]["coverage"], &defs["coverage"]),
        (&diff["mismatch"], &defs["mismatch"]),
        (&diff["mismatch"]["context"][0], &defs["sample"]),
    ] {
        for field in shape["required"].as_array().unwrap() {
            assert!(
                value.get(field.as_str().unwrap()).is_some(),
                "missing {field} in {value}"
            );
        }
        for name in value.as_object().unwrap().keys() {
            let spec = shape["properties"]
                .get(name)
                .unwrap_or_else(|| panic!("undocumented {name} in {value}"));
            if let Some(expected) = spec.get("const") {
                assert_eq!(value[name], *expected);
            }
        }
    }
}

#[test]
fn concrete_maps_require_the_same_effective_parameters_and_port_widths() {
    let p = setup();
    emit(
        &p,
        &["--top", "CounterPair", "--param", "W=4", "--out", "top.sv"],
    );
    success(&linked(&p, &["--json"]));
    let bytes = fs::read(p.0.join("map.json")).unwrap();
    let mut map: Value = serde_json::from_slice(&bytes).unwrap();
    let root = map["modules"].as_array_mut().unwrap().last_mut().unwrap();
    let signal = root["symbols"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|s| s["name"] == "sum")
        .unwrap();
    signal["effective_width"] = json!(8);
    p.write("map.json", &map.to_string());
    let stale = linked(&p, &["--json"]);
    failure(&stale);
    assert_eq!(report(&stale)["diagnostics"][0]["code"], "E_TRACE_MAP");

    emit(
        &p,
        &["--top", "CounterPair", "--param", "W=8", "--out", "top.sv"],
    );
    let different = linked(&p, &["--json"]);
    failure(&different);
    let d = &report(&different)["diagnostics"][0];
    assert_eq!(d["code"], "E_TRACE_MAP");
    assert!(d["message"].as_str().unwrap().contains("parameters"));
}

#[test]
fn recursive_root_and_nested_ports_link_to_distinct_files() {
    let p = TestProject::new();
    p.write(
        "pipe.syl",
        include_str!("../../../../examples/std/pipeline.syl"),
    );
    let args = [
        "pipe.syl",
        "--top",
        "ElasticDelay",
        "--param",
        "T_WIDTH=8",
        "--param",
        "LATENCY=3",
    ];
    let run = |command, extra: &[&str]| p.run("", &[&[command][..], &args, extra].concat());
    success(&run(
        "emit",
        &["--out-dir", "rtl", "--source-map", "map.json"],
    ));
    success(&run("sim", &["--vcd", "native.vcd"]));
    let linked = trace(&run(
        "trace",
        &["--vcd", "native.vcd", "--source-map", "map.json", "--json"],
    ));
    let signals = linked["signals"].as_array().unwrap();
    let generated = |path| {
        let signal = signals.iter().find(|s| s["path"] == path).unwrap();
        Path::new(signal["rtl"]["file"].as_str().unwrap())
    };
    assert!(generated("ElasticDelay.clk").ends_with("ElasticDelay.sv"));
    assert!(
        generated("ElasticDelay.gen_if_1.first.clk").ends_with("ElasticDelay__syl_template.sv")
    );
}
