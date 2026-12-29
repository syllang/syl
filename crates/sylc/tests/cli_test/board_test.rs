use super::*;

const BLINK: &str = r#"
cell Blink<D: Domain>(clk: in Clock<D>, button_n: in Reset<D, Async, ActiveLow>) -> led_n: Bit {
    reg counter: UInt<20> reset(button_n, 0)
    next counter := counter + 1
    led_n := counter[19]
}
"#;
const BOARD: &str = r#"
schema_version = 1
name = "iCEBreaker"
target = "ice40"
device = "up5k"
package = "sg48"
constraints = "pins.pcf"
clock = "clk"
frequency_mhz = 12.0
"#;
const PCF: &str = "set_io clk 35\nset_io button_n 10\nset_io led_n 37  # green\n";
const BUILD: &[&str] = &[
    "build",
    "--top",
    "Blink",
    "blink.syl",
    "--board",
    "board",
    "--diagnostics-format",
    "json",
];

fn board_project() -> TestProject {
    let p = TestProject::new();
    p.write("blink.syl", BLINK);
    p.write("board/board.toml", BOARD);
    p.write("board/pins.pcf", PCF);
    p
}

#[test]
fn constraints_are_portable_and_frequencies_remain_targets() {
    let project = board_project();
    let result = project.run("", BUILD);
    success(&result);
    let human = String::from_utf8(result.stdout).unwrap();
    assert!(
        human.contains("constraint 12 MHz") && human.contains("timing unavailable"),
        "{human}"
    );
    let root = project.0.join("build");
    assert!(
        fs::read_to_string(root.join("board.toml"))
            .unwrap()
            .contains("board.pcf")
    );
    assert_eq!(
        fs::read_to_string(root.join("board.pcf")).unwrap(),
        "set_io button_n 10\nset_io clk 35\nset_io led_n 37\n"
    );
    let sdc = fs::read_to_string(root.join("board.sdc")).unwrap();
    assert!(
        sdc.starts_with("create_clock -name clk -period 83.3333")
            && sdc.ends_with("[get_ports clk]\n")
    );
    let saved = project.run("", &["report", "build", "--json"]);
    success(&saved);
    let json: Value = serde_json::from_slice(&saved.stdout).unwrap();
    assert_eq!(json["board"]["target"], "ice40");
    assert_eq!(json["board"]["frequency_mhz"], 12.0);
    assert!(json["synthesis"].is_null());
    success(&project.run(
        "",
        &[
            "build",
            "--top",
            "Blink",
            "blink.syl",
            "--board",
            "build/board.toml",
            "--out-dir",
            "copy",
        ],
    ));
    assert_eq!(
        fs::read(project.0.join("copy/report.json")).unwrap(),
        saved.stdout
    );
}

#[test]
fn validates_complete_scalar_and_vector_pin_coverage_and_unique_package_pins() {
    let project = board_project();
    project.write(
        "blink.syl",
        r#"
cell Blink(clk: in Clock, button_n: in Reset) -> leds: UInt<2> {
    reg counter: UInt<2> reset(button_n, 0)
    next counter := counter + 1
    leds := counter
}
"#,
    );
    let valid = "set_io clk 35\nset_io button_n 10\nset_io leds[0] 37\nset_io leds[1] 11\n";
    for input in [
        valid.replace("set_io clk 35", ""),
        valid.replace("set_io leds[0] 37", ""),
        valid.replace("leds[1]", "leds"),
        valid.replace("leds[1]", "leds[2]"),
        valid.replace("leds[1]", "leds[0]"),
        valid.replace("leds[1]", "leds[01]"),
        valid.replace("leds[1]", "unknown"),
        valid.replace("11", "37"),
        valid.replace("11", "0; exec"),
        valid.replace("set_io clk", "set_frequency clk"),
        valid.replace("clk 35", "clk[0] 35"),
    ] {
        project.write("board/pins.pcf", &input);
        let result = project.run("", BUILD);
        failure(&result);
        assert_eq!(
            report(&result)["diagnostics"][0]["code"],
            "E_BOARD",
            "{input}"
        );
    }
    assert!(!project.0.join("build").exists());
    project.write("board/pins.pcf", valid);
    success(&project.run("", BUILD));
}

#[test]
fn rejects_unsafe_or_inconsistent_board_and_device_options() {
    let project = board_project();
    for manifest in [
        BOARD.replace("version = 1", "version = 2"),
        BOARD.replace("sg48", "--timing-allow-fail"),
        BOARD.replace("up5k", "up5k --force"),
        BOARD.replace("clk", "button_n"),
        BOARD.replace("clk", "clk; exec"),
        BOARD.replace("ice40", "xc7"),
        BOARD.replace("pins.pcf", "unknown.pcf"),
        BOARD.replace("12.0", "0.0"),
        BOARD.replace("12.0", "inf"),
        BOARD.replace("12.0", "nan"),
        format!("{BOARD}unknown = true\n"),
    ] {
        project.write("board/board.toml", &manifest);
        let result = project.run("", BUILD);
        failure(&result);
        assert_eq!(
            report(&result)["diagnostics"][0]["code"],
            "E_BOARD",
            "{manifest}"
        );
    }
    project.write("board/board.toml", BOARD);
    let result = project.run(
        "",
        &[
            "synth",
            "--top",
            "Blink",
            "blink.syl",
            "--board",
            "board",
            "--target",
            "ecp5",
            "--diagnostics-format",
            "json",
        ],
    );
    failure(&result);
    assert_eq!(report(&result)["diagnostics"][0]["code"], "E_BOARD");
    assert!(!project.0.join("build").exists());
}

#[test]
fn neither_board_manifest_nor_pin_file_can_be_overwritten_through_an_alias() {
    for name in ["board.toml", "pins.pcf"] {
        let project = board_project();
        let input = project.0.join("board").join(name);
        let contents = fs::read(&input).unwrap();
        let old = project.write("build/Blink.sv", "previous design");
        fs::hard_link(&input, project.0.join("build/board.sdc")).unwrap();
        let result = project.run("", BUILD);
        failure(&result);
        assert_eq!(report(&result)["diagnostics"][0]["code"], "E_CLI");
        assert_eq!(fs::read(input).unwrap(), contents);
        assert_eq!(fs::read_to_string(old).unwrap(), "previous design");
    }
}

const ROUTE: &[&str] = &[
    "synth",
    "blink.syl",
    "--top",
    "Blink",
    "--board",
    "board/board.toml",
    "--place-route",
    "--json",
    "--diagnostics-format",
    "json",
];

fn route_tools_available() -> bool {
    synth_test::available("yosys", "-V") && synth_test::available("nextpnr-ice40", "--version")
}

#[test]
fn place_route_requires_an_explicit_board() {
    let project = board_project();
    let out = project.run(
        "",
        &[
            "synth",
            "blink.syl",
            "--top",
            "Blink",
            "--target",
            "ice40",
            "--place-route",
            "--diagnostics-format",
            "json",
        ],
    );
    failure(&out);
    assert_eq!(report(&out)["diagnostics"][0]["code"], "E_BOARD");
    assert!(!project.0.join("build").exists());
}

#[test]
fn routed_frequency_and_path_delays_come_from_the_constrained_nextpnr_report() {
    if !route_tools_available() {
        return;
    }
    let project = board_project();
    let result = project.run("", ROUTE);
    success(&result);
    assert_eq!(report(&result)["diagnostics"], json!([]));
    let saved: Value = serde_json::from_slice(&result.stdout).unwrap();
    let placement = &saved["place_route"];
    let timing = &placement["timing"];
    assert_eq!(saved["synthesis"]["target"], "ice40");
    assert_eq!(timing["constraint_mhz"], 12.0);
    let root = project.0.join("build");
    assert!(root.join("routed.asc").metadata().unwrap().len() > 0);
    let raw: Value = serde_json::from_slice(&fs::read(root.join("route.json")).unwrap()).unwrap();
    assert_eq!(placement["utilization"], raw["utilization"]);
    let clock = timing["clock_net"].as_str().unwrap();
    assert_eq!(timing["achieved_mhz"], raw["fmax"][clock]["achieved"]);
    assert!(timing["achieved_mhz"].as_f64().unwrap() >= 12.0);
    let critical = &timing["critical_paths"][0];
    assert!(critical["from"].as_str().unwrap().ends_with(clock));
    assert!(critical["to"].as_str().unwrap().ends_with(clock));
    let path = raw["critical_paths"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["from"] == critical["from"] && p["to"] == critical["to"])
        .unwrap();
    let measured = path["path"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["delay"].as_f64().unwrap())
        .sum::<f64>();
    assert!((critical["delay_ns"].as_f64().unwrap() - measured).abs() < 1e-6);
    let human = project.run("", &["report"]);
    success(&human);
    let text = String::from_utf8(human.stdout).unwrap();
    assert!(text.contains("estimated routed Fmax") && text.contains("constraint 12 MHz"));
    let mut invalid = saved.clone();
    invalid["board"]["frequency_mhz"] = json!(1.0);
    project.write("stale.json", &invalid.to_string());
    let rejected = project.run(
        "",
        &["report", "stale.json", "--diagnostics-format", "json"],
    );
    failure(&rejected);
    assert_eq!(report(&rejected)["diagnostics"][0]["code"], "E_REPORT");
}

#[test]
fn a_routed_design_without_register_to_register_paths_has_no_fmax() {
    if !route_tools_available() {
        return;
    }
    let project = board_project();
    project.write("blink.syl", r#"
cell Blink<D: Domain>(clk: in Clock<D>, button_n: in Reset<D, Async, ActiveLow>, d: in Bit) -> led_n: Bit {
    reg q: Bit reset(button_n, 0)
    next q := d
    led_n := q
}
"#);
    project.write("board/pins.pcf", &format!("{PCF}set_io d 11\n"));
    let output = project.run("", ROUTE);
    success(&output);
    let saved: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert!(saved["place_route"]["utilization"].is_object());
    assert!(saved["place_route"]["timing"].is_null());
}

#[test]
fn a_route_that_misses_timing_does_not_replace_the_previous_report() {
    if !route_tools_available() {
        return;
    }
    let project = board_project();
    let old = project.write("build/report.json", "previous result");
    project.write("board/board.toml", &BOARD.replace("12.0", "1000.0"));
    let output = project.run("", ROUTE);
    failure(&output);
    let code = &report(&output)["diagnostics"][0]["code"];
    assert!(code == "E_TOOL" || code == "E_ROUTE");
    assert_eq!(fs::read_to_string(old).unwrap(), "previous result");
    assert!(!project.0.join("build/routed.asc").exists());
}
