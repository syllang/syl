use super::*;

#[path = "synth_guards_test.rs"]
mod guards;

const COUNTERS: &str = include_str!("../../../../examples/mvp/counter.syl");
const MEM: &str = include_str!("../../../../examples/std/mem.syl");
const LOGGER: &str = include_str!("../../../../examples/soc/serial_logger.syl");

pub(super) fn available(tool: &str, version: &str) -> bool {
    match Command::new(tool).arg(version).output() {
        Ok(out) => {
            success(&out);
            true
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            eprintln!("Skipping optional {tool} check because it is missing");
            false
        }
        Err(e) => panic!("cannot probe {tool}: {e}"),
    }
}

fn summary(out: &Output) -> Value {
    success(out);
    serde_json::from_slice(&out.stdout).unwrap()
}

#[cfg(unix)]
#[test]
fn yosys_abc_handles_nontrivial_temporary_paths_and_cleans_up() {
    if !available("yosys", "-V") {
        return;
    }
    let project = TestProject::new();
    project.write("counter.syl", COUNTERS);
    let tmp = project.0.join("temporary root 路径 #1");
    fs::create_dir(&tmp).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_sylc"))
        .current_dir(&project.0)
        .env("TMPDIR", &tmp)
        .args([
            "synth",
            "counter.syl",
            "--top",
            "CounterPair",
            "--param",
            "W=8",
            "--target",
            "generic",
            "--json",
        ])
        .output()
        .unwrap();
    let report = summary(&output);
    assert_eq!(report["synthesis"]["resources"]["ff"], 16);
    assert_eq!(report["synthesis"]["port_widths"]["sum"], 8);
    assert!(fs::read_dir(tmp).unwrap().next().is_none());
}

#[test]
fn keyword_parameters_and_ports_keep_their_raw_names_across_yosys_and_reports() {
    if !available("yosys", "-V") {
        return;
    }
    let project = TestProject::new();
    project.write(
        "top.syl",
        r#"
        cell module<parameter: nat = 4,>(input: in UInt<parameter>, output: out UInt<parameter>) {
            signal wire: UInt<parameter> := input
            output := wire
        }
        "#,
    );
    let report = summary(&project.run(
        "",
        &[
            "synth",
            "top.syl",
            "--top",
            "module",
            "--param",
            "parameter=7",
            "--json",
        ],
    ));
    assert_eq!(report["top"], "syl_module");
    assert!(project.0.join("build/syl_module.sv").is_file());
    assert_eq!(
        report["synthesis"]["port_widths"],
        serde_json::json!({ "input": 7, "output": 7 })
    );
    let saved = summary(&project.run("", &["report", "build", "--json"]));
    assert_eq!(saved, report);
}

#[test]
fn serial_logger_synthesizes_from_a_portable_filelist_with_measured_rtl_evidence() {
    if !available("yosys", "-V") {
        return;
    }
    let project = TestProject::new();
    project.write("logger.syl", LOGGER);
    let dir = "board builds; not a command";
    let output = project.run(
        "",
        &[
            "synth",
            "--top",
            "SerialLogger",
            "logger.syl",
            "--target",
            "generic",
            "--out-dir",
            dir,
            "--json",
            "--diagnostics-format",
            "json",
        ],
    );
    let json = summary(&output);
    assert_eq!(report(&output)["diagnostics"], json!([]));
    let root = project.0.join(dir);
    assert_eq!(fs::read(root.join("report.json")).unwrap(), output.stdout);
    assert_eq!(summary(&project.run("", &["report", dir, "--json"])), json);
    assert_eq!(
        json["modules"].as_array().unwrap().last().unwrap(),
        "SerialLogger"
    );
    let synth = &json["synthesis"];
    assert_eq!(synth["target"], "generic");
    assert_eq!(synth["resources"]["lut"], synth["cells"]["$lut"]);
    assert!(synth["resources"]["ff"].as_u64().unwrap() > 0);
    assert!(synth["resources"]["bram"].is_null() && synth["resources"]["dsp"].is_null());
    let memories = synth["memories"].as_array().unwrap();
    assert!(
        memories
            .iter()
            .any(|m| m["width"] == 16 && m["depth"] == 16)
    );
    assert!(synth["rtl_path"]["depth"].as_u64().unwrap() > 0);
    assert!(json["timing"].is_null());
    let script = fs::read_to_string(root.join("synth.ys")).unwrap();
    assert!(!script.contains(dir));
    assert!(script.contains("check -assert"));
    let listing = fs::read_to_string(root.join("filelist.f")).unwrap();
    assert_eq!(
        script
            .lines()
            .filter_map(|s| s.strip_prefix("read_verilog -sv -defer "))
            .collect::<Vec<_>>(),
        listing.lines().collect::<Vec<_>>()
    );
    if available("verilator", "--version") {
        success(
            &Command::new("verilator")
                .current_dir(&root)
                .args([
                    "--lint-only",
                    "--sv",
                    "--top-module",
                    "SerialLogger",
                    "-f",
                    "filelist.f",
                ])
                .output()
                .unwrap(),
        );
    }
}

#[test]
fn reported_ram_inference_matches_each_family_and_netlist() {
    if !available("yosys", "-V") {
        return;
    }
    let project = TestProject::new();
    project.write("mem.syl", MEM);
    for (family, kind, count) in [
        ("xc7", "RAMB18E1", 1),
        ("ecp5", "DP16KD", 1),
        ("ice40", "SB_RAM40_4K", 4),
    ] {
        let json = summary(&project.run(
            "",
            &[
                "synth",
                "--top",
                "ByteMaskedRam",
                "mem.syl",
                "--target",
                family,
                "--param",
                "LANES=4",
                "--param",
                "DEPTH=512",
                "--param",
                "ADDR_W=9",
                "--json",
            ],
        ));
        let synth = &json["synthesis"];
        assert_eq!(synth["target"], family);
        assert_eq!(
            synth["parameters"],
            json!({"LANES":4, "DEPTH":512, "ADDR_W":9})
        );
        assert_eq!(synth["port_widths"]["wdata"], 32);
        assert_eq!(synth["memories"][0]["width"], 32);
        assert_eq!(synth["memories"][0]["depth"], 512);
        assert_eq!(synth["resources"]["bram"], count);
        assert_eq!(synth["cells"][kind], count);
        let mapped: Value =
            serde_json::from_slice(&fs::read(project.0.join("build/netlist.json")).unwrap())
                .unwrap();
        let inferred = mapped["modules"]["ByteMaskedRam"]["cells"]
            .as_object()
            .unwrap()
            .values()
            .filter(|cell| cell["type"] == kind)
            .count();
        assert_eq!(inferred, count, "wrong mapped count on {family}");
    }
}

#[test]
fn multiplication_maps_to_a_dsp_and_modified_counts_are_rejected() {
    if !available("yosys", "-V") {
        return;
    }
    let project = TestProject::new();
    project.write(
        "product.syl",
        "cell Product(a: in UInt<16>, b: in UInt<16>) -> y: UInt<16> { y := a * b }\n",
    );
    let mut json = summary(&project.run(
        "",
        &[
            "synth",
            "--top",
            "Product",
            "product.syl",
            "--target",
            "xc7",
            "--json",
        ],
    ));
    assert_eq!(json["synthesis"]["resources"]["dsp"], 1);
    assert_eq!(json["synthesis"]["cells"]["DSP48E1"], 1);
    json["synthesis"]["resources"]["dsp"] = json!(0);
    project.write("modified.json", &json.to_string());
    let result = project.run(
        "",
        &["report", "modified.json", "--diagnostics-format", "json"],
    );
    failure(&result);
    assert_eq!(report(&result)["diagnostics"][0]["code"], "E_REPORT");
}

#[test]
fn invalid_specializations_fail_before_starting_a_tool() {
    let project = TestProject::new();
    project.write("counter.syl", COUNTERS);
    for params in [
        &[][..],
        &["--param", "W=0"],
        &["--param", "W=true"],
        &["--param", "W=1", "--param", "W=2"],
        &["--param", "W=8", "--param", "W; write_json injected=2"],
        &["--param", "W=1; write_json injected"],
    ] {
        let result = Command::new(env!("CARGO_BIN_EXE_sylc"))
            .current_dir(&project.0)
            .env("PATH", &project.0)
            .args([
                "synth",
                "counter.syl",
                "--top",
                "Counter",
                "--diagnostics-format",
                "json",
            ])
            .args(params)
            .output()
            .unwrap();
        failure(&result);
        assert_eq!(
            report(&result)["diagnostics"][0]["code"],
            "E_SYNTH",
            "{params:?}"
        );
    }
    assert!(!project.0.join("build").exists());
    assert!(!project.0.join("injected").exists());
}

#[test]
fn absent_tools_and_netlist_aliases_preserve_sources_and_the_previous_build() {
    let project = TestProject::new();
    let source = project.write("top.syl", CLEAN);
    let saved = project.write("build/report.json", "last successful result");
    let args = [
        "synth",
        "top.syl",
        "--top",
        "Top",
        "--diagnostics-format",
        "json",
    ];
    let result = Command::new(env!("CARGO_BIN_EXE_sylc"))
        .current_dir(&project.0)
        .env("PATH", &project.0)
        .args(args)
        .output()
        .unwrap();
    failure(&result);
    let diagnostics = report(&result);
    assert_eq!(diagnostics["diagnostics"][0]["code"], "E_TOOL");
    assert!(
        diagnostics["diagnostics"][0]["message"]
            .as_str()
            .unwrap()
            .contains("yosys")
    );
    if available("yosys", "-V") {
        fs::hard_link(&source, project.0.join("build/netlist.json")).unwrap();
        let result = project.run("", &args);
        failure(&result);
        assert_eq!(report(&result)["diagnostics"][0]["code"], "E_CLI");
    }
    assert_eq!(fs::read_to_string(&source).unwrap(), CLEAN);
    assert_eq!(fs::read_to_string(saved).unwrap(), "last successful result");
    assert!(!project.0.join("build/Top.sv").exists());
}

#[test]
fn boolean_and_type_width_specializations_are_checked_against_yosys() {
    if !available("yosys", "-V") {
        return;
    }
    let project = TestProject::new();
    project.write(
        "pipeline.syl",
        include_str!("../../../../examples/std/pipeline.syl"),
    );
    let json = summary(&project.run(
        "",
        &[
            "synth",
            "pipeline.syl",
            "--top",
            "stage_link",
            "--param",
            "T_WIDTH=9",
            "--param",
            "HOLD_PAYLOAD=true",
            "--param",
            "COLLAPSE_BUBBLE=false",
            "--json",
        ],
    ));
    let synth = &json["synthesis"];
    assert_eq!(
        synth["parameters"],
        json!({
            "T_WIDTH":9, "HOLD_PAYLOAD":true, "COLLAPSE_BUBBLE": false
        })
    );
    assert_eq!(synth["port_widths"]["up_payload"], 9);
}

#[test]
fn comparison_is_signed_current_minus_prior_and_requires_matching_measurements() {
    if !available("yosys", "-V") {
        return;
    }
    let project = TestProject::new();
    project.write("counters.syl", COUNTERS);
    let synthesize = |dir, top, width, target| {
        summary(&project.run(
            "",
            &[
                "synth",
                "counters.syl",
                "--top",
                top,
                "--param",
                width,
                "--target",
                target,
                "--out-dir",
                dir,
                "--json",
            ],
        ))
    };
    let first = synthesize("prior", "Counter", "W=8", "generic");
    let second = synthesize("current", "Counter", "W=12", "generic");
    for (a, b, ff) in [("prior", "current", -4), ("current", "prior", 4)] {
        let comparison = summary(&project.run("", &["report", a, "--compare", b, "--json"]));
        assert_eq!(comparison["delta"]["resources"]["ff"], ff);
        assert_eq!(comparison["delta"]["memory_bits"], 0);
        assert!(comparison["delta"]["resources"]["dsp"].is_null());
        let change = comparison["delta"]["changed_cells"]
            .as_object()
            .unwrap()
            .iter()
            .filter(|(kind, _)| kind.contains("DFF"))
            .map(|(_, n)| n.as_i64().unwrap())
            .sum::<i64>();
        assert_eq!(change, ff);
    }
    let human = project.run("", &["report", "current/report.json", "--compare", "prior"]);
    success(&human);
    let text = String::from_utf8(human.stdout).unwrap();
    assert!(
        text.contains("FF +4") && text.contains("Parameter values differ"),
        "{text}"
    );
    assert_eq!(
        summary(&project.run("", &["report", "prior", "--json"])),
        first
    );
    assert_eq!(
        summary(&project.run("", &["report", "current", "--json"])),
        second
    );

    synthesize("family", "Counter", "W=12", "ice40");
    synthesize("other", "CounterPair", "W=12", "generic");
    success(&project.run("", &["build", "counters.syl", "--top", "Counter"]));
    for path in ["family", "other", "build", "missing.json"] {
        let output = project.run(
            "",
            &[
                "report",
                "current",
                "--compare",
                path,
                "--diagnostics-format",
                "json",
            ],
        );
        failure(&output);
        assert_eq!(report(&output)["diagnostics"][0]["code"], "E_REPORT");
    }
}
