use serde_json::{Value, json};
use std::{
    fs,
    process::{Command, Output},
};

#[path = "support/simulation_dir_test.rs"]
mod simulation_dir;
use simulation_dir::{SimulationDir, run, tool_available};

const MAP: &str = r#"schema_version = 1
name = "Example"
address_width = 8
data_width = 32

[[registers]]
name = "irq"
offset = 4
fields = [
    { name = "busy", access = "ro", lsb = 7, width = 1 },
    { name = "events", access = "w1c", lsb = 8, width = 4, reset = 0 },
]
"#;

fn sylc(work: &SimulationDir) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_sylc"));
    cmd.current_dir(&work.0);
    cmd
}

fn failed(output: Output) -> Value {
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(output.stdout.is_empty());
    let json: Value = serde_json::from_slice(&output.stderr).unwrap();
    assert_eq!(json["schema_version"], 1);
    json["diagnostics"][0].clone()
}

#[test]
fn the_help_screen_includes_a_valid_starter_map() {
    let work = SimulationDir::new("csr");
    let help = run(sylc(&work).args(["csr", "--help"]), "register map help");
    let help = String::from_utf8(help.stdout).unwrap();
    let (_, example) = help.split_once("Example map").unwrap();
    fs::write(work.0.join("example.toml"), example).unwrap();
    run(
        sylc(&work).args(["csr", "example.toml", "--check"]),
        "check help example",
    );
}

#[test]
fn check_is_write_free_and_normal_generation_is_deterministic() {
    let work = SimulationDir::new("csr");
    fs::write(work.0.join("map.toml"), MAP).unwrap();
    let output = run(
        sylc(&work).args(["csr", "map.toml", "--check", "--diagnostics-format", "json"]),
        "validate register map",
    );
    assert!(output.stdout.is_empty());
    assert_eq!(
        serde_json::from_slice::<Value>(&output.stderr).unwrap(),
        json!({"schema_version":1,"diagnostics":[]})
    );
    assert_eq!(fs::read_dir(&work.0).unwrap().count(), 1);
    for dir in ["generated", "second", "generated"] {
        run(
            sylc(&work).args(["csr", "map.toml", "--out-dir", dir]),
            "generate register map",
        );
        assert_eq!(fs::read_dir(work.0.join(dir)).unwrap().count(), 4);
    }
    for file in ["Example.syl", "Example.h", "Example.rs", "Example.md"] {
        let bytes = fs::read(work.0.join("generated").join(file)).unwrap();
        assert!(!bytes.is_empty());
        assert_eq!(bytes, fs::read(work.0.join("second").join(file)).unwrap());
    }
    run(
        sylc(&work).args(["fmt", "--check", "generated/Example.syl"]),
        "verify generated formatting",
    );
    run(
        sylc(&work).args(["check", "generated/Example.syl"]),
        "type-check generated SimpleBus slave",
    );
}

#[test]
fn invalid_schema_never_opens_outputs_and_retains_related_locations() {
    let work = SimulationDir::new("csr");
    let source = MAP.replace("lsb = 8", "lsb = 7");
    fs::write(work.0.join("map.toml"), &source).unwrap();
    let args = ["csr", "map.toml", "--out-dir", "generated"];
    let diagnostic = failed(
        sylc(&work)
            .args(["--diagnostics-format", "json"])
            .args(args)
            .output()
            .unwrap(),
    );
    assert_eq!(diagnostic["code"], "E_CSR_OVERLAP");
    assert_eq!(diagnostic["source"], "syl_csr");
    assert_eq!(diagnostic["location"]["file"], "map.toml");
    assert_eq!(diagnostic["location"]["start_line"], 11);
    assert_eq!(diagnostic["related"][0]["location"]["start_line"], 10);
    assert!(!work.0.join("generated").exists());
    let output = sylc(&work).args(args).output().unwrap();
    let error = String::from_utf8(output.stderr).unwrap();
    assert!(error.contains("error[E_CSR_OVERLAP]"));
    assert!(error.contains("map.toml:11:"));
    assert!(error.contains("map.toml:10:"));

    fs::create_dir(work.0.join("generated")).unwrap();
    let output = work.0.join("generated/Example.h");
    fs::write(&output, "unmodified").unwrap();
    fs::write(work.0.join("map.toml"), source.replace("lsb", "lssb")).unwrap();
    let diagnostic = failed(
        sylc(&work)
            .args(args)
            .args(["--diagnostics-format", "json"])
            .output()
            .unwrap(),
    );
    assert_eq!(diagnostic["code"], "E_CSR_SCHEMA");
    assert_eq!(fs::read_to_string(output).unwrap(), "unmodified");
}

#[test]
fn output_preflight_protects_the_map_manifest_summaries_and_sibling_outputs() {
    for protected in ["map.toml", "syl.toml", "vendor.json", "Example.rs"] {
        let work = SimulationDir::new("csr");
        fs::write(work.0.join("map.toml"), MAP).unwrap();
        fs::write(
            work.0.join("syl.toml"),
            "[paths]\nopaque_summaries = ['vendor.json']",
        )
        .unwrap();
        fs::write(
            work.0.join("vendor.json"),
            r#"{"schema_version":1,"summaries":[]}"#,
        )
        .unwrap();
        fs::write(work.0.join("Example.rs"), "existing").unwrap();
        let original = fs::read(work.0.join(protected)).unwrap();
        fs::hard_link(work.0.join(protected), work.0.join("Example.md")).unwrap();
        let diagnostic = failed(
            sylc(&work)
                .args([
                    "csr",
                    "map.toml",
                    "--out-dir",
                    ".",
                    "--diagnostics-format",
                    "json",
                ])
                .output()
                .unwrap(),
        );
        assert_eq!(diagnostic["code"], "E_CLI");
        assert_eq!(fs::read(work.0.join(protected)).unwrap(), original);
        assert!(!work.0.join("Example.syl").exists());
        assert!(!work.0.join("Example.h").exists());
    }
}

#[test]
fn requires_one_output_mode_and_rejects_misplaced_legacy_flags() {
    let work = SimulationDir::new("csr");
    fs::write(work.0.join("map.toml"), MAP).unwrap();
    for args in [
        &["csr", "map.toml"][..],
        &["csr", "map.toml", "--wiring"],
        &["csr", "map.toml", "--check", "--wiring"],
        &["csr", "map.toml", "--check", "--out-dir", "ignored"],
        &["--out-dir", "ignored", "csr", "map.toml", "--check"],
        &["--out", "ignored", "csr", "map.toml", "--check"],
        &["ignored", "csr", "map.toml", "--check"],
    ] {
        let result = sylc(&work).args(args).output().unwrap();
        assert!(!result.status.success(), "unexpected success for {args:?}");
        assert!(!work.0.join("ignored").exists());
    }
}

fn generate_word(work: &SimulationDir, bits: u64, mask: u64) -> u64 {
    let offset = (1_u64 << 32) - bits / 8;
    let text = format!(
        r#"
schema_version = 1
name = "Wide"
address_width = 32
data_width = {bits}
[[registers]]
name = "data"
offset = {offset}
fields = [{{ name = "value", access = "rw", lsb = 0, width = {bits}, reset = "0x{mask:x}" }}]
"#
    );
    fs::write(work.0.join("map.toml"), text).unwrap();
    run(
        sylc(work).args(["csr", "map.toml", "--out-dir", "."]),
        "generate single word",
    );
    offset
}

#[test]
fn first_and_last_byte_lanes_work_at_every_supported_word_width() {
    let lint = tool_available("verilator");
    for bits in [8, 16, 32, 64] {
        let work = SimulationDir::new("csr");
        let mask = u64::MAX >> (64 - bits);
        let offset = generate_word(&work, bits, mask);
        let after = (mask & !0xff) & !(0xff << (bits - 8));
        let steps = json!([
            {"drive":{"rst":1, "bus_req_valid":0, "bus_rsp_ready":1, "bus_addr":offset,
                      "bus_write":1, "bus_wdata":0, "bus_wstrb":1},
             "clocks":["clk"], "expect":{"rw_data_value":mask}},
            {"drive":{"rst":0, "bus_req_valid":1},
             "clocks":["clk"], "expect":{"rw_data_value":mask & !0xff, "bus_err":0}},
            {"drive":{"bus_wstrb":1 << (bits / 8 - 1)},
             "clocks":["clk"], "expect":{"rw_data_value":after, "bus_err":0}},
            {"drive":{"bus_write":0}, "clocks":["clk"],
             "expect":{"bus_rsp_valid":1, "bus_rdata":after, "bus_err":0}},
        ]);
        simulate(&work, "Wide", steps);
        if lint {
            emit(&work, "Wide");
            run(
                Command::new("verilator").current_dir(&work.0).args([
                    "--lint-only",
                    "--sv",
                    "--top-module",
                    "Wide",
                    "Wide.sv",
                ]),
                "lint upper address and reset bits",
            );
        }
    }
}

fn simulate(work: &SimulationDir, top: &str, steps: Value) {
    fs::write(work.0.join("steps.json"), steps.to_string()).unwrap();
    run(
        sylc(work).args([
            "sim",
            &format!("{top}.syl"),
            "--top",
            top,
            "--stimulus",
            "steps.json",
            "--fail-on-x",
        ]),
        "native register simulation",
    );
}

fn emit(work: &SimulationDir, top: &str) {
    run(
        sylc(work).args(["emit", &format!("{top}.syl"), "--out", &format!("{top}.sv")]),
        "emit register SystemVerilog",
    );
}

fn exercise_firmware(work: &SimulationDir, rust: &str, _c: &str) {
    fs::write(work.0.join("firmware_test.rs"), rust).unwrap();
    let rust_binary = work
        .0
        .join(format!("firmware_rs{}", std::env::consts::EXE_SUFFIX));
    run(
        Command::new("rustc")
            .current_dir(&work.0)
            .args(["--edition=2024", "-Dwarnings", "firmware_test.rs", "-o"])
            .arg(&rust_binary),
        "compile Rust firmware",
    );
    run(&mut Command::new(rust_binary), "exercise Rust constants");

    #[cfg(unix)]
    {
        fs::write(work.0.join("firmware_test.c"), _c).unwrap();
        run(
            Command::new("cc").current_dir(&work.0).args([
                "-std=c11",
                "-pedantic",
                "-Wall",
                "-Wextra",
                "-Werror",
                "firmware_test.c",
                "-o",
                "firmware_c",
            ]),
            "compile C firmware",
        );
        run(
            &mut Command::new(work.0.join("firmware_c")),
            "exercise C constants",
        );
    }
}

#[path = "csr_test/signed_test.rs"]
mod signed_test;

#[path = "csr_test/timer_test.rs"]
mod timer_test;

#[path = "csr_test/wiring_test.rs"]
mod wiring_test;

#[path = "csr_test/dma_test.rs"]
mod dma_test;
