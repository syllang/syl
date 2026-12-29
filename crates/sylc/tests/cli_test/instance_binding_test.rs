use super::*;

const SKID: &str = include_str!("../../../../examples/std/skid.syl");
const JSON: &str = "--diagnostics-format=json";

fn design() -> TestProject {
    let p = TestProject::new();
    p.write("syl.toml", "[paths]\nworkspace_roots=['src']\n");
    p.write("src/skid_test.syl", SKID);
    p
}

fn select(p: &TestProject, width: u32) -> Value {
    let result = p.run(
        "",
        &[
            "instance",
            "--top",
            "SkidBuffer",
            "--param",
            &format!("T_WIDTH={width}"),
            "--out",
            "selected.json",
        ],
    );
    success(&result);
    serde_json::from_slice(&fs::read(p.0.join("selected.json")).unwrap()).unwrap()
}

#[test]
fn skid_buffer_widths_reach_check_inspect_and_both_native_wave_ports() {
    let p = design();
    for width in [1, 8, 32] {
        let saved = select(&p, width);
        success(&p.run("", &["check", "--instance", "selected.json"]));
        let inspected = p.run("", &["--instance", "selected.json", "inspect", "--json"]);
        success(&inspected);
        let report: Value = serde_json::from_slice(&inspected.stdout).unwrap();
        assert_eq!(report["top"], saved["top"]);
        assert_eq!(report["hierarchy"][0]["parameters"], saved["parameters"]);
        for port in ["up_payload", "down_payload"] {
            assert_eq!(saved["port_widths"][port], width);
            let signal = report["signals"]
                .as_array()
                .unwrap()
                .iter()
                .find(|entry| entry["physical_name"] == port)
                .unwrap();
            assert_eq!(signal["width"], width);
        }
        let simulated = p.run(
            "",
            &["sim", "--instance", "selected.json", "--vcd", "wave.vcd"],
        );
        success(&simulated);
        let direct = p.run(
            "",
            &[
                "sim",
                "--manifest",
                "syl.toml",
                "--top",
                "skid_test.SkidBuffer",
                "--param",
                &format!("T_WIDTH={width}"),
            ],
        );
        success(&direct);
        assert_eq!(direct.stdout, simulated.stdout);
        let global = p.run(
            "",
            &[
                "--manifest",
                "syl.toml",
                "sim",
                "--top",
                "skid_test.SkidBuffer",
                "--param",
                &format!("T_WIDTH={width}"),
            ],
        );
        success(&global);
        assert_eq!(global.stdout, simulated.stdout);
        let wave = fs::read_to_string(p.0.join("wave.vcd")).unwrap();
        let expected = format!("$var wire {width} ");
        assert_eq!(
            wave.lines()
                .filter(|line| line.starts_with(&expected) && line.ends_with(" payload $end"))
                .count(),
            2
        );
    }
}

#[test]
fn trace_links_a_saved_specialization_to_native_history_and_generated_declarations() {
    let p = design();
    let selected = select(&p, 8);
    let top = selected["top"].as_str().unwrap();
    let signal = format!("{top}.down.payload");
    success(&p.run(
        "",
        &["sim", "--instance", "selected.json", "--vcd", "skid.vcd"],
    ));
    success(&p.run(
        "",
        &[
            "emit",
            "--top",
            "SkidBuffer",
            "--out",
            "skid.sv",
            "--source-map",
            "skid.map.json",
        ],
    ));
    let query = || {
        p.run(
            "",
            &[
                "trace",
                "--instance",
                "selected.json",
                "--vcd",
                "skid.vcd",
                "--signal",
                &signal,
                "--changes",
                "--source-map",
                "skid.map.json",
                "--json",
                JSON,
            ],
        )
    };
    let output = query();
    success(&output);
    let result: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(result["kind"], "syl.trace");
    assert_eq!(result["top"], top);
    assert_eq!(result["vcd"]["provenance"]["status"], "verified");
    let payload = &result["signals"][0];
    assert_eq!(payload["path"], signal);
    assert_eq!(payload["width"], 8);
    assert_eq!(payload["rtl"]["path"], "SkidBuffer.down_payload");
    assert_eq!(payload["changes"][0]["value"], "xxxxxxxx");
    assert_eq!(payload["changes"][1]["value"], "00000000");
    assert!(
        payload["source"]["uri"]
            .as_str()
            .unwrap()
            .ends_with("skid_test.syl")
    );
    select(&p, 16);
    let stale = query();
    failure(&stale);
    assert_eq!(report(&stale)["diagnostics"][0]["code"], "E_TRACE_STALE");
    assert!(stale.stdout.is_empty());
}

#[test]
fn specialized_commands_refuse_templates_conflicting_options_and_stale_inputs() {
    let p = design();
    success(&p.run(
        "",
        &[
            "instance",
            "--template",
            "--top",
            "SkidBuffer",
            "--out",
            "open.json",
        ],
    ));
    for command in ["sim", "inspect", "prove", "cover", "replay", "trace"] {
        let mut args = vec![command, "--instance", "open.json", JSON];
        if command == "replay" {
            args.extend(["--witness", "case.json"]);
        }
        if command == "trace" {
            args.extend(["--vcd", "wave.vcd"]);
        }
        let template = p.run("", &args);
        failure(&template);
        assert!(
            report(&template)["diagnostics"][0]["message"]
                .as_str()
                .unwrap()
                .contains("concrete instance")
        );
        for extra in [["--top", "SkidBuffer"], ["--param", "T_WIDTH=8"]] {
            assert_eq!(
                p.run("", &[&args[..], &extra].concat()).status.code(),
                Some(2)
            );
        }
    }
    assert!(!p.0.join("target").exists());
    select(&p, 8);
    let saved = fs::read(p.0.join("selected.json")).unwrap();
    let args = ["sim", "--instance", "selected.json", "--vcd"];
    failure(&p.run("", &[&args[..], &["selected.json"]].concat()));
    assert_eq!(fs::read(p.0.join("selected.json")).unwrap(), saved);
    p.write("src/skid_test.syl", &format!("// edited\n{SKID}"));
    failure(&p.run("", &[&args[..], &["wave.vcd"]].concat()));
    assert!(!p.0.join("wave.vcd").exists());
}

fn read_json(p: &TestProject, path: &str) -> Value {
    serde_json::from_slice(&fs::read(p.0.join(path)).unwrap()).unwrap()
}

fn measure_skid(p: &TestProject, rtl: &str, width: u32, binding: &str) {
    if !super::synth_test::available("iverilog", "-V") {
        return;
    }
    p.write(
        "measure_test.sv",
        &format!(
            r#"
module Measure;
  SkidBuffer {binding} dut();
  initial begin
    if ($bits(dut.up_payload) != {width}) $fatal(1, "bad up width");
    if ($bits(dut.down_payload) != {width}) $fatal(1, "bad down width");
  end
endmodule
"#
        ),
    );
    success(
        &Command::new("iverilog")
            .current_dir(&p.0)
            .args([
                "-g2012",
                "-s",
                "Measure",
                "-o",
                "measure",
                rtl,
                "measure_test.sv",
            ])
            .output()
            .unwrap(),
    );
    success(
        &Command::new("vvp")
            .current_dir(&p.0)
            .arg("measure")
            .output()
            .unwrap(),
    );
}

#[test]
fn both_emit_layouts_and_source_maps_agree_with_icarus() {
    let p = design();
    for width in [1, 8, 32] {
        let saved = select(&p, width);
        success(&p.run(
            "",
            &[
                "emit",
                "--instance",
                "selected.json",
                "--source-comments",
                "--out",
                "top.sv",
                "--source-map",
                "top.json",
            ],
        ));
        success(&p.run(
            "",
            &[
                "--top",
                "SkidBuffer",
                "emit",
                "--param",
                &format!("T_WIDTH={width}"),
                "--source-comments",
                "--out-dir",
                "split",
                "--source-map",
                "split.json",
            ],
        ));
        let text = fs::read_to_string(p.0.join("top.sv")).unwrap();
        assert_eq!(
            text,
            fs::read_to_string(p.0.join("split/SkidBuffer.sv")).unwrap()
        );
        assert!(text.contains(&format!("localparam T_WIDTH = {width}")));
        for file in ["top.json", "split.json"] {
            let map = read_json(&p, file);
            assert_eq!(map["mode"], "concrete");
            assert_eq!(map["parameters"], saved["parameters"]);
            let root = map["modules"].as_array().unwrap().last().unwrap();
            for symbol in root["symbols"].as_array().unwrap() {
                let name = symbol["name"].as_str().unwrap();
                if symbol["kind"] == "port" {
                    assert_eq!(symbol["effective_width"], saved["port_widths"][name]);
                    if name.ends_with("payload") {
                        assert_eq!(symbol["width"], "T_WIDTH");
                    }
                }
                let offset = symbol["generated"]["start_byte"].as_u64().unwrap() as usize;
                assert!(text[offset..].starts_with(name));
            }
        }
        measure_skid(&p, "top.sv", width, "");
    }
}

#[test]
fn a_template_is_marked_and_remains_overridable() {
    let p = design();
    success(&p.run(
        "",
        &[
            "instance",
            "--top",
            "SkidBuffer",
            "--template",
            "--out",
            "open.json",
        ],
    ));
    success(&p.run(
        "",
        &[
            "emit",
            "--instance",
            "open.json",
            "--out",
            "top.sv",
            "--source-map",
            "map.json",
        ],
    ));
    let ordinary = p.run("", &["emit", "--top", "SkidBuffer"]);
    success(&ordinary);
    assert_eq!(ordinary.stdout, fs::read(p.0.join("top.sv")).unwrap());
    let map = read_json(&p, "map.json");
    assert_eq!(map["mode"], "template");
    assert_eq!(map["parameters"], json!({}));
    measure_skid(&p, "top.sv", 1, "");
    measure_skid(&p, "top.sv", 8, "#(.T_WIDTH(8))");
}

#[test]
fn failed_bindings_never_publish_or_truncate_existing_outputs() {
    let p = design();
    let map = p.write("map.json", "previous map");
    for extra in [
        &["--param", "T_WIDTH=0"][..],
        &["--param", "T_WIDTH=false"],
        &["--param", "T_WIDTH=8", "--param", "T_WIDTH=8"],
        &["--param", "T_WIDTH=8", "--param", "TYPO=1"],
        &["--param", "T_WIDTH=18446744073709551616"],
    ] {
        let args = [
            "emit",
            "--top",
            "SkidBuffer",
            "--out-dir",
            "new",
            "--source-map",
            "map.json",
            JSON,
        ];
        let run = p.run("", &[&args[..], extra].concat());
        failure(&run);
        assert!(!p.0.join("new").exists());
        assert_eq!(fs::read_to_string(&map).unwrap(), "previous map");
    }
    failure(&p.run("", &["emit", "--param", "T_WIDTH=8", "--out-dir", "new"]));
    assert!(!p.0.join("new").exists());
}

#[test]
fn build_delivers_the_same_instance_in_rtl_markdown_and_json() {
    let p = design();
    for width in [1, 8, 32] {
        let saved = select(&p, width);
        let out = p.run(
            "",
            &[
                "build",
                "--instance",
                "selected.json",
                "--source-map",
                "b.json",
                "--json",
            ],
        );
        success(&out);
        let report = read_json(&p, "build/report.json");
        assert_eq!(report["mode"], "concrete");
        assert_eq!(report["parameters"], saved["parameters"]);
        assert_eq!(read_json(&p, "b.json")["parameters"], saved["parameters"]);
        let interface = &report["interface"];
        assert!(interface["parameters"][0]["default_expr"].is_null());
        for port in interface["ports"].as_array().unwrap() {
            let name = port["name"].as_str().unwrap();
            assert_eq!(port["effective_width"], saved["port_widths"][name]);
            if name.ends_with("payload") {
                assert_eq!(port["width_expr"], "T_WIDTH");
            }
        }
        let markdown = fs::read_to_string(p.0.join("build/interface.md")).unwrap();
        assert!(markdown.contains("**concrete**"));
        assert!(markdown.contains(&format!("| `T_WIDTH` | {width} |")));
        let direct = p.run(
            "",
            &[
                "build",
                "--top",
                "SkidBuffer",
                "--param",
                &format!("T_WIDTH={width}"),
                "--out-dir",
                "direct",
                "--json",
            ],
        );
        success(&direct);
        assert_eq!(out.stdout, direct.stdout);
        let reread = p.run("", &["report", "--json"]);
        success(&reread);
        assert_eq!(out.stdout, reread.stdout);
        let emitted = p.run("", &["emit", "--instance", "selected.json"]);
        success(&emitted);
        assert_eq!(
            emitted.stdout,
            fs::read(p.0.join("build/SkidBuffer.sv")).unwrap()
        );
        measure_skid(&p, "build/SkidBuffer.sv", width, "");
    }
}

#[test]
fn report_rechecks_dimensions_and_accepts_pre_binding_templates() {
    let p = design();
    select(&p, 8);
    success(&p.run("", &["build", "--instance", "selected.json"]));
    let base = read_json(&p, "build/report.json");
    for (pointer, replacement) in [
        ("/parameters/T_WIDTH", json!("9")),
        ("/parameters/T_WIDTH", json!(false)),
        ("/mode", json!("template")),
        ("/interface/ports/0/effective_width", json!(5)),
        ("/interface/ports/0/width_expr", json!("(".repeat(10000))),
    ] {
        let mut altered = base.clone();
        *altered.pointer_mut(pointer).unwrap() = replacement;
        p.write("invalid.json", &altered.to_string());
        let output = p.run("", &["report", "invalid.json", JSON]);
        failure(&output);
        assert_eq!(report(&output)["diagnostics"][0]["code"], "E_REPORT");
    }
    success(&p.run("", &["build", "--top", "SkidBuffer"]));
    let mut template = read_json(&p, "build/report.json");
    assert_eq!(template["mode"], "template");
    assert_eq!(template["parameters"], json!({}));
    assert!(
        fs::read_to_string(p.0.join("build/interface.md"))
            .unwrap()
            .contains("**template**")
    );
    for key in ["mode", "parameters"] {
        template.as_object_mut().unwrap().remove(key);
    }
    p.write("legacy.json", &template.to_string());
    success(&p.run("", &["report", "legacy.json", "--json"]));
    measure_skid(&p, "build/SkidBuffer.sv", 32, "#(.T_WIDTH(32))");
}

#[test]
fn yosys_checks_the_delivered_parameters_including_dependent_defaults() {
    if !super::synth_test::available("yosys", "-V") {
        return;
    }
    let p = TestProject::new();
    p.write(
        "top.syl",
        r#"
cell Top<N:nat,W:nat=N+1,EN:bool=true>(x:in UInt<W>) -> y:UInt<W> {
    if EN { y := x } else { y := 0 }
}
"#,
    );
    success(&p.run(
        "",
        &[
            "instance",
            "top.syl",
            "--top",
            "Top",
            "--param",
            "N=7",
            "--param",
            "EN=false",
            "--out",
            "selected.json",
        ],
    ));
    success(&p.run("", &["synth", "top.syl", "--instance", "selected.json"]));
    let report = read_json(&p, "build/report.json");
    assert_eq!(report["parameters"], json!({"N":"7","W":"8","EN":false}));
    assert_eq!(
        report["synthesis"]["parameters"],
        json!({"N":7,"W":8,"EN":false})
    );
    assert_eq!(report["synthesis"]["port_widths"], json!({"x":8, "y":8}));
    assert!(
        !fs::read_to_string(p.0.join("build/synth.ys"))
            .unwrap()
            .contains("chparam")
    );
    let emitted = p.run("", &["emit", "top.syl", "--instance", "selected.json"]);
    success(&emitted);
    assert_eq!(emitted.stdout, fs::read(p.0.join("build/Top.sv")).unwrap());
    let mut mismatch = report;
    mismatch["synthesis"]["parameters"]["EN"] = json!(true);
    p.write("mismatch.json", &mismatch.to_string());
    failure(&p.run("", &["report", "mismatch.json"]));
}

#[test]
fn explicit_parameters_share_checked_projection_errors_before_any_outputs() {
    let p = TestProject::new();
    p.write(
        "bus.syl",
        r#"
cell Leaf<K:nat=3>(q:inout [pow2(K)] Bit, d:in Bit) { q[7] := d }
cell Top<N:nat=2, M:nat=N+1>(q:inout [pow2(M)] Bit, d:in Bit) {
    place Leaf<M>(q:q, d:d)
}
"#,
    );
    let options = ["bus.syl", "--top", "Top", "--param", "N=1", JSON];
    let checked = p.run("", &[&["check"][..], &options].concat());
    failure(&checked);
    let expected = report(&checked);
    let d = &expected["diagnostics"][0];
    assert_eq!(d["code"], "E_MIDDLE_DRIVER_PLACE_OUT_OF_BOUNDS");
    assert_eq!(d["location"]["file"], "bus.syl");
    assert_eq!(d["related"][0]["location"]["file"], "bus.syl");
    let existing = p.write("map.json", "keep");
    for command in [
        &["emit", "--out-dir", "rtl", "--source-map", "map.json"][..],
        &["build", "--source-map", "map.json"],
        &["synth"],
        &["inspect"],
        &["sim", "--vcd", "bad.vcd"],
        &["prove", "--out-dir", "job"],
        &["cover", "--out-dir", "job"],
        &["replay", "--witness", "missing.json"],
    ] {
        let rejected = p.run("", &[command, &options].concat());
        failure(&rejected);
        assert_eq!(report(&rejected), expected, "{command:?}");
    }
    let inferred = p.run("", &["inspect", "bus.syl", "--param", "N=1", JSON]);
    failure(&inferred);
    assert_eq!(report(&inferred), expected);
    assert_eq!(fs::read_to_string(existing).unwrap(), "keep");
    for path in ["rtl", "build", "bad.vcd", "job"] {
        assert!(!p.0.join(path).exists(), "{path}");
    }
}
