use serde_json::Value;
use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

const SYLC: &str = env!("CARGO_BIN_EXE_sylc");
const VENDOR: &str = include_str!("import_sv_test/vendor_test.sv");

fn available() -> bool {
    let supported = Command::new("verilator")
        .arg("--version")
        .output()
        .is_ok_and(|result| result.status.success());
    if !supported {
        eprintln!("SKIP import-sv integration: Verilator unavailable");
    }
    supported
}

fn run(dir: &Path, tool: &str, args: &[&str]) -> Output {
    Command::new(tool)
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap()
}

fn success(output: Output) -> String {
    assert!(
        output.status.success(),
        "stdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

fn failure(output: Output, expected: &str) {
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(output.stdout.is_empty());
    let report: Value = serde_json::from_slice(&output.stderr).unwrap();
    let error = &report["diagnostics"][0];
    assert_eq!(error["code"], "E_IMPORT_SV", "{report}");
    assert!(
        error["message"].as_str().unwrap().contains(expected),
        "{report}"
    );
}

fn import_command(dir: &Path, extra: &[&str]) -> Command {
    let mut args = vec![
        "import-sv",
        "vendor.sv",
        "--top",
        "Vendor",
        "--name",
        "Bias",
        "--out-dir",
        "generated",
        "--diagnostics-format",
        "json",
    ];
    args.extend(extra);
    let mut command = Command::new(SYLC);
    command.current_dir(dir).args(args);
    command
}

fn import(dir: &Path, extra: &[&str]) -> Output {
    import_command(dir, extra).output().unwrap()
}

fn checked_rtl(dir: &Path, files: &[&str]) {
    let mut lint = vec!["--lint-only", "--sv", "--top-module", "Top"];
    lint.extend(files);
    success(run(dir, "verilator", &lint));
    if Command::new("iverilog").arg("-V").output().is_ok()
        && Command::new("vvp").arg("-V").output().is_ok()
    {
        let mut build = vec!["-g2012", "-s", "tb", "-o", "sim"];
        build.extend(files);
        build.push("tb.sv");
        success(run(dir, "iverilog", &build));
        assert!(success(run(dir, "vvp", &["sim"])).contains("PASS"));
        return;
    }
    // The baseline CI image installs Verilator but may not have Icarus.
    if ["make", "g++"]
        .iter()
        .all(|tool| Command::new(tool).arg("--version").output().is_ok())
    {
        let mut build = vec![
            "--binary",
            "--build",
            "-j",
            "2",
            "--timing",
            "--sv",
            "--top-module",
            "tb",
            "--Mdir",
            "obj_dir",
        ];
        build.extend(files);
        build.push("tb.sv");
        success(run(dir, "verilator", &build));
        let output = Command::new(dir.join("obj_dir/Vtb"))
            .current_dir(dir)
            .output()
            .unwrap();
        assert!(success(output).contains("PASS"));
    } else {
        eprintln!("SKIP runtime checks: install Icarus or make and g++ for Verilator");
    }
}

#[cfg(unix)]
#[test]
fn import_and_check_agree_across_nontrivial_temporary_paths() {
    if !available() {
        return;
    }
    let work = tempfile::tempdir().unwrap();
    let dir = work.path();
    fs::write(
        dir.join("vendor.sv"),
        "module Vendor(input logic signed [3:0] x, output logic signed [3:0] y); assign y=x; endmodule",
    )
    .unwrap();
    success(import(dir, &[]));
    let tmp = dir.join("temporary root 路径 #1");
    fs::create_dir(&tmp).unwrap();
    success(
        import_command(dir, &["--check"])
            .env("TMPDIR", &tmp)
            .output()
            .unwrap(),
    );
    assert!(fs::read_dir(tmp).unwrap().next().is_none());
}

#[test]
fn emitted_syl_links_to_clocked_signed_vendor_rtl_and_preserves_the_declared_reset() {
    if !available() {
        return;
    }
    let work = tempfile::tempdir().unwrap();
    let dir = work.path();
    fs::write(dir.join("vendor.sv"), VENDOR).unwrap();
    fs::write(
        dir.join("top.syl"),
        include_str!("import_sv_test/top_test.syl"),
    )
    .unwrap();
    fs::write(
        dir.join("tb.sv"),
        include_str!("import_sv_test/bench_test.sv"),
    )
    .unwrap();
    let args = [
        "--param",
        "W=8",
        "--param",
        "BIAS=-2",
        "--port",
        "signal=x",
        "--domain",
        "D",
        "--clock",
        "clk",
        "--reset",
        "rst_n:async-low",
    ];
    success(import(dir, &args));
    let binding: Value =
        serde_json::from_slice(&fs::read(dir.join("generated/Bias.json")).unwrap()).unwrap();
    assert_eq!(binding["schema_version"], 1);
    assert_eq!(binding["abi"]["cell"], "Bias");
    assert_eq!(binding["abi"]["parameters"][1]["value"], "-2");
    assert_eq!(binding["abi"]["parameters"][1]["literal"], "4'she");
    assert_eq!(binding["abi"]["parameters"][2]["width"], 1);
    assert_eq!(binding["abi"]["parameters"][2]["overridden"], false);
    assert_eq!(
        binding["abi"]["ports"][1]["syl_type"],
        "Reset<D, Async, ActiveLow>"
    );
    assert_eq!(binding["abi"]["ports"][2]["sv_name"], "signal");
    assert_eq!(binding["abi"]["ports"][2]["syl_name"], "x");
    assert_eq!(binding["abi"]["ports"][2]["syl_type"], "SInt<8>");
    assert_eq!(
        binding["sources"][0]["path"],
        Path::new("..").join("vendor.sv").to_str().unwrap()
    );
    success(run(dir, SYLC, &["emit", "top.syl", "--out", "top.sv"]));
    let top = fs::read_to_string(dir.join("top.sv")).unwrap();
    assert!(top.contains("Bias bias_inst"));
    assert!(!top.contains("module Bias"));
    checked_rtl(dir, &["vendor.sv", "generated/Bias.sv", "top.sv"]);
}

#[test]
fn unchanged_import_is_reproducible_and_check_does_not_update_modified_inputs_or_outputs() {
    if !available() {
        return;
    }
    let work = tempfile::tempdir().unwrap();
    let dir = work.path();
    let vendor = dir.join("vendor.sv");
    let source = "module Vendor(input a, output y); assign y = a; endmodule\n";
    fs::write(&vendor, source).unwrap();
    success(import(dir, &[]));
    let json = dir.join("generated/Bias.json");
    let declaration = dir.join("generated/Bias.syl");
    let bytes = fs::read(&json).unwrap();
    success(import(dir, &[]));
    assert_eq!(fs::read(&json).unwrap(), bytes);
    success(import(dir, &["--check"]));
    let mut tampered: Value = serde_json::from_slice(&bytes).unwrap();
    tampered["abi"]["ports"][0]["width"] = Value::from(42);
    fs::write(&json, serde_json::to_vec(&tampered).unwrap()).unwrap();
    failure(import(dir, &["--check"]), "binding ABI");
    fs::write(&json, &bytes).unwrap();
    failure(import(dir, &["--port", "a=x", "--check"]), "stale");
    fs::write(&vendor, format!("{source}// modified\n")).unwrap();
    failure(import(dir, &["--check"]), "stale");
    assert_eq!(fs::read(&json).unwrap(), bytes);
    success(import(dir, &[]));
    assert_ne!(fs::read(&json).unwrap(), bytes);
    fs::write(&declaration, "// hand edited\n").unwrap();
    failure(import(dir, &[]), "modified");
    assert_eq!(fs::read_to_string(declaration).unwrap(), "// hand edited\n");
}

#[test]
fn unsafe_or_ambiguous_arguments_fail_before_running_any_frontend() {
    let work = tempfile::tempdir().unwrap();
    let dir = work.path();
    for (args, expected) in [
        (
            vec!["--param", "W=8", "--param", "W=9"],
            "duplicate --param",
        ),
        (vec!["--param", "W=-2;"], "decimal"),
        (vec!["--param", "W=18446744073709551616"], "64-bit"),
        (vec!["--port", "a=map"], "invalid Syl identifier"),
        (
            vec!["--port", "a.b=q"],
            "unsupported SystemVerilog identifier",
        ),
        (vec!["--port", "a=xx", "--port", "a=yy"], "duplicate --port"),
        (vec!["--port", "a=../foo"], "invalid Syl identifier"),
        (
            vec!["--clock", "clk", "--reset", "clk:sync-low"],
            "distinct",
        ),
        (vec!["--clock", "clk", "--reset", "rst"], "SV:MODE"),
        (vec!["--domain", "D"], "require --clock"),
    ] {
        failure(import(dir, &args), expected);
    }
    fs::write(dir.join("vendor.sv"), VENDOR).unwrap();
    let output = Command::new(SYLC)
        .current_dir(dir)
        .env("PATH", dir)
        .args([
            "import-sv",
            "vendor.sv",
            "--top",
            "Vendor",
            "--out-dir",
            "generated",
            "--diagnostics-format",
            "json",
        ])
        .output()
        .unwrap();
    failure(output, "requires Verilator");
    assert!(!dir.join("generated").exists());
}

#[test]
fn parameter_truncation_bad_directions_and_unsupported_interfaces_fail_before_output() {
    if !available() {
        return;
    }
    let work = tempfile::tempdir().unwrap();
    let dir = work.path();
    let vendor = dir.join("vendor.sv");
    fs::write(&vendor, "module Vendor #(parameter int W=8, parameter signed [3:0] B=0) (input [W-1:0] a, output [W-1:0] y); assign y=a; endmodule").unwrap();
    for (args, expected) in [
        (vec!["--param", "B=8"], "implicit conversion"),
        (vec!["--param", "W=4294967304"], "implicit conversion"),
        (vec!["--param", "W=0"], "range"),
        (vec!["--param", "BAD=1"], "BAD"),
        (vec!["--clock", "y"], "one-bit unsigned input"),
        (vec!["--clock", "a"], "one-bit unsigned input"),
        (vec!["--port", "a=y"], "duplicate Syl"),
        (vec!["--port", "a=Bias"], "conflicts with a port"),
        (vec!["--port", "bad=x"], "unknown SV port"),
    ] {
        failure(import(dir, &args), expected);
    }
    fs::write(&vendor, "module Vendor(input real a); endmodule").unwrap();
    failure(import(dir, &[]), "unsupported SV type");
    fs::write(&vendor, VENDOR).unwrap();
    failure(
        import(
            dir,
            &[
                "--port",
                "signal=x",
                "--clock",
                "clk",
                "--reset",
                "rst_n:async-high",
            ],
        ),
        "edge",
    );
    assert!(!dir.join("generated").exists());
}

#[test]
fn a_hard_link_to_the_input_cannot_be_overwritten_even_if_it_is_the_last_planned_output() {
    if !available() {
        return;
    }
    let work = tempfile::tempdir().unwrap();
    let dir = work.path();
    let source = "module Vendor(input a); endmodule\n";
    fs::write(dir.join("vendor.sv"), source).unwrap();
    fs::create_dir(dir.join("generated")).unwrap();
    fs::hard_link(dir.join("vendor.sv"), dir.join("generated/Bias.json")).unwrap();
    failure(import(dir, &[]), "binding");
    assert_eq!(fs::read_to_string(dir.join("vendor.sv")).unwrap(), source);
    assert!(!dir.join("generated/Bias.syl").exists());
    assert!(!dir.join("generated/Bias.sv").exists());
}

#[test]
fn package_typedefs_and_packed_arrays_preserve_the_concrete_boundary() {
    if !available() {
        return;
    }
    let work = tempfile::tempdir().unwrap();
    let dir = work.path();
    fs::write(
        dir.join("defs.sv"),
        "package defs; typedef logic signed [6:0] byte_t; endpackage",
    )
    .unwrap();
    fs::write(
        dir.join("vendor.sv"),
        r#"
        module Vendor #(parameter int W=4, parameter int Q=$clog2(W))(
            input defs::byte_t payload,
            input [1:0][W-1:0] bits__packed,
            output [Q-1:0] sel,
            inout wire [7:5] io
        );
            assign sel = bits__packed[0][Q-1:0];
        endmodule"#,
    )
    .unwrap();
    let args = [
        "import-sv",
        "defs.sv",
        "vendor.sv",
        "--top",
        "Vendor",
        "--out-dir",
        "gen",
        "--param",
        "W=8",
    ];
    success(run(dir, SYLC, &args));
    let binding: Value =
        serde_json::from_slice(&fs::read(dir.join("gen/Syl_Vendor.json")).unwrap()).unwrap();
    let ports = &binding["abi"]["ports"];
    assert_eq!(ports[0]["syl_type"], "SInt<7>");
    assert_eq!(ports[1]["syl_type"], "UInt<16>");
    assert_eq!(ports[1]["packed"][0]["left"], 1);
    assert_eq!(ports[1]["packed"][1]["left"], 7);
    assert_eq!(ports[2]["syl_type"], "UInt<3>");
    assert_eq!(ports[3]["direction"], "inout");
    assert_eq!(ports[3]["packed"][0]["right"], 5);
    assert_eq!(binding["sources"].as_array().unwrap().len(), 2);
}

#[test]
fn signedness_comes_from_the_outer_packed_type_or_an_explicit_error_on_legacy_xml() {
    if !available() {
        return;
    }
    let work = tempfile::tempdir().unwrap();
    let dir = work.path();
    fs::write(
        dir.join("vendor.sv"),
        r#"
        typedef logic signed [2:0] word_t;
        module Vendor(input word_t [2:0] a, output word_t [2:0] y,
                      input logic signed [1:0][2:0] b);
            assign y = a;
        endmodule"#,
    )
    .unwrap();
    let result = import(dir, &[]);
    if result.status.success() {
        success(result);
        let declaration = fs::read_to_string(dir.join("generated/Bias.syl")).unwrap();
        assert!(declaration.contains("a: in UInt<9>"));
        assert!(declaration.contains("y: out UInt<9>"));
        assert!(declaration.contains("b: in SInt<6>"));
    } else {
        assert!(
            run(dir, "verilator", &["--xml-only", "--version"])
                .status
                .success()
        );
        failure(result, "ambiguous signed packed array");
    }
}

#[test]
fn generated_edges_are_checked_and_a_sync_reset_cannot_be_imported_as_async() {
    if !available() {
        return;
    }
    let work = tempfile::tempdir().unwrap();
    let dir = work.path();
    let vendor = dir.join("vendor.sv");
    fs::write(
        &vendor,
        r#"
        module Vendor #(parameter bit ENABLE=1)(input clk, input a, output logic y);
            generate if (ENABLE) begin: enabled
                always_ff @(posedge clk) y <= a;
            end endgenerate
        endmodule"#,
    )
    .unwrap();
    failure(import(dir, &[]), "edge");
    fs::write(
        &vendor,
        r#"
        module Vendor(input clk, input [1:0] a, output logic [1:0] y);
            for (genvar i=0; i<2; ++i) begin: lane
                always_ff @(negedge clk) y[i] <= a[i];
            end
        endmodule"#,
    )
    .unwrap();
    failure(import(dir, &["--clock", "clk"]), "edge");
    fs::write(
        &vendor,
        r#"
        module Vendor(input clk, input rst_n, input a, output logic y);
            always_ff @(posedge clk) if (!rst_n) y <= 0; else y <= a;
        endmodule"#,
    )
    .unwrap();
    failure(
        import(dir, &["--clock", "clk", "--reset", "rst_n:async-low"]),
        "reset edge",
    );
    success(import(
        dir,
        &["--clock", "clk", "--reset", "rst_n:sync-low"],
    ));
}

#[test]
fn an_independent_falling_clock_cannot_be_disguised_as_an_async_reset() {
    if !available() {
        return;
    }
    let work = tempfile::tempdir().unwrap();
    let dir = work.path();
    for other_process in ["", "always_ff @(posedge clk) z <= a;"] {
        fs::write(
            dir.join("vendor.sv"),
            format!(
                "module Vendor(input clk, input rst_n, input a, output logic y, z);
                    always_ff @(negedge rst_n) y <= a;
                    {other_process}
                 endmodule"
            ),
        )
        .unwrap();
        failure(
            import(dir, &["--clock", "clk", "--reset", "rst_n:async-low"]),
            "same SV event list",
        );
        assert!(!dir.join("generated").exists());
    }
}

#[test]
fn unsupported_parameter_types_and_implicit_file_dependencies_are_rejected() {
    if !available() {
        return;
    }
    let work = tempfile::tempdir().unwrap();
    let dir = work.path();
    let vendor = dir.join("vendor.sv");
    fs::write(
        &vendor,
        "module Vendor #(parameter type T = logic [7:0])(input T a); endmodule",
    )
    .unwrap();
    failure(import(dir, &[]), "unsupported SV type");
    fs::write(
        &vendor,
        r#"typedef enum logic signed [2:0] { A=3'd1, B=3'd2 } state_t;
        module Vendor(input state_t a, output state_t y); assign y=a; endmodule"#,
    )
    .unwrap();
    failure(import(dir, &[]), "unsupported SV type");
    fs::write(
        &vendor,
        "module Vendor #(parameter logic [7:0] UNKNOWN='x)(input a); endmodule",
    )
    .unwrap();
    failure(import(dir, &[]), "known integral");
    let header = dir.join("defs.svh");
    fs::write(&header, "typedef logic [6:0] data_t;").unwrap();
    fs::write(
        &vendor,
        format!(
            "\x60include \"{}\"\nmodule Vendor(input data_t x); endmodule\n",
            header.to_str().unwrap().replace('\\', "/")
        ),
    )
    .unwrap();
    failure(import(dir, &[]), "unexpected SV dependency");
    assert!(!dir.join("generated").exists());
}

#[path = "import_sv_test/array_test.rs"]
mod array_test;

#[path = "import_sv_test/keyword_test.rs"]
mod keyword_test;

#[test]
fn relative_bindings_survive_relocation_and_missing_outputs_can_be_restored() {
    if !available() {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let original = temp.path().join("first checkout");
    let moved = temp.path().join("second checkout");
    fs::create_dir(&original).unwrap();
    fs::write(
        original.join("vendor.sv"),
        "module Vendor(input a); endmodule",
    )
    .unwrap();
    success(import(&original, &[]));
    fs::rename(original, &moved).unwrap();
    success(import(&moved, &["--check"]));
    for extension in ["syl", "sv", "json"] {
        let path = moved.join(format!("generated/Bias.{extension}"));
        let expected = fs::read(&path).unwrap();
        fs::remove_file(&path).unwrap();
        failure(import(&moved, &["--check"]), "binding");
        assert!(!path.exists());
        success(import(&moved, &[]));
        assert_eq!(fs::read(path).unwrap(), expected);
    }
}

#[test]
fn prior_generated_files_protected_by_the_project_cannot_be_replaced() {
    if !available() {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    fs::write(dir.join("vendor.sv"), "module Vendor(input a); endmodule").unwrap();
    success(import(dir, &[]));
    let manifest = dir.join("generated/Bias.json");
    let syl = dir.join("generated/Bias.syl");
    let sv = dir.join("generated/Bias.sv");
    fs::hard_link(&manifest, dir.join("summary.toml")).unwrap();
    fs::write(
        dir.join("syl.toml"),
        "[paths]\nopaque_summaries=['summary.toml']\n",
    )
    .unwrap();
    let before = [&syl, &sv, &manifest].map(|p| fs::read(p).unwrap());
    let result = import(dir, &["--port", "a=x"]);
    assert!(!result.status.success());
    let report: Value = serde_json::from_slice(&result.stderr).unwrap();
    assert!(
        report["diagnostics"][0]["message"]
            .as_str()
            .unwrap()
            .contains("overwrite input"),
        "{report}"
    );
    assert_eq!([&syl, &sv, &manifest].map(|p| fs::read(p).unwrap()), before);
}

#[test]
fn regenerated_bindings_cannot_overwrite_a_locked_adapter() {
    if !available() {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    fs::write(dir.join("vendor.sv"), "module Vendor(input a); endmodule").unwrap();
    success(import(dir, &[]));
    let manifest = dir.join("syl.toml");
    fs::write(
        &manifest,
        "schema_version=1\n[ip]\nfiles=['generated/Bias.sv']\n",
    )
    .unwrap();
    syl_session::ProjectManifest::update_lockfile(&manifest).unwrap();
    let files = ["Bias.syl", "Bias.sv", "Bias.json"].map(|name| dir.join("generated").join(name));
    let before = files.each_ref().map(|file| fs::read(file).unwrap());
    let result = import(dir, &["--port", "a=x"]);
    assert!(!result.status.success());
    let report: Value = serde_json::from_slice(&result.stderr).unwrap();
    assert_eq!(report["diagnostics"][0]["code"], "E_CLI", "{report}");
    assert_eq!(files.each_ref().map(|file| fs::read(file).unwrap()), before);
}

#[cfg(unix)]
#[test]
fn source_identity_checks_do_not_hold_a_descriptor_per_input() {
    let dir = tempfile::tempdir().unwrap();
    let files: Vec<_> = (0..96).map(|i| format!("source_{i}.sv")).collect();
    for (i, path) in files.iter().enumerate() {
        fs::write(
            dir.path().join(path),
            format!("module Vendor{i}(input a,output y); assign y=a; endmodule\n"),
        )
        .unwrap();
    }
    fs::hard_link(dir.path().join(&files[0]), dir.path().join("alias.sv")).unwrap();
    let import = |extra: &[&str]| {
        // Limit the compiler subprocess only. The final hard link is detected
        // before starting Verilator even on hosts without an HDL toolchain.
        Command::new("sh")
            .current_dir(dir.path())
            .args(["-c", r#"ulimit -n 64 && exec "$@""#, "import-test"])
            .arg(SYLC)
            .args([
                "import-sv",
                "--top",
                "Vendor0",
                "--name",
                "Bound",
                "--out-dir",
                "generated",
                "--diagnostics-format",
                "json",
            ])
            .args(&files)
            .args(extra)
            .output()
            .unwrap()
    };
    failure(import(&["alias.sv"]), "duplicate SV source");
    if available() {
        success(import(&[]));
        success(import(&["--check"]));
        let manifest: Value =
            serde_json::from_slice(&fs::read(dir.path().join("generated/Bound.json")).unwrap())
                .unwrap();
        assert_eq!(manifest["sources"].as_array().unwrap().len(), files.len());
    }
}
