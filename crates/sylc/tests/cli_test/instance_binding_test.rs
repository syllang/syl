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
    for command in ["sim", "inspect", "prove", "cover", "replay"] {
        let mut args = vec![command, "--instance", "open.json", JSON];
        if command == "replay" {
            args.extend(["--witness", "case.json"]);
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
