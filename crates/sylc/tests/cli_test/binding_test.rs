use super::*;

const SOURCE: &str = "vendor dir/chip; test.sv";
const BINDING: &str = "generated/Bias.json";
const VENDOR: &str = include_str!("../import_sv_test/vendor_test.sv");
const TOP: &str = include_str!("../import_sv_test/top_test.syl");
const BUILD: &[&str] = &[
    "build",
    "--top",
    "Top",
    "top.syl",
    "--binding",
    BINDING,
    "--json",
];

fn fixture() -> TestProject {
    let p = TestProject::new();
    p.write(SOURCE, VENDOR);
    p.write("top.syl", TOP);
    success(&p.run(
        "",
        &[
            "import-sv",
            SOURCE,
            "--top",
            "Vendor",
            "--name",
            "Bias",
            "--out-dir",
            "generated",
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
        ],
    ));
    p
}

#[test]
fn linked_clocked_rtl_is_portable_and_synthesizable() {
    if !synth_test::available("verilator", "--version") {
        return;
    }
    let p = fixture();
    let build = p.run("", BUILD);
    success(&build);
    let root = p.0.join("build");
    let json: Value = serde_json::from_slice(&build.stdout).unwrap();
    assert_eq!(
        json["filelist"],
        json!(["external.0.sv", "external.1.sv", "Top.sv"])
    );
    assert_eq!(
        json["bindings"],
        json!([{"cell":"Bias", "sources":["external.0.sv","external.1.sv"]}])
    );
    assert_eq!(
        fs::read_to_string(root.join("external.0.sv")).unwrap(),
        VENDOR
    );
    assert_eq!(
        fs::read(root.join("external.1.sv")).unwrap(),
        fs::read(p.0.join("generated/Bias.sv")).unwrap()
    );
    success(
        &Command::new("verilator")
            .current_dir(&root)
            .args([
                "--lint-only",
                "--sv",
                "--top-module",
                "Top",
                "-f",
                "filelist.f",
            ])
            .output()
            .unwrap(),
    );
    if synth_test::available("yosys", "-V") {
        let mut args = BUILD.to_vec();
        args[0] = "synth";
        let output = p.run("", &args);
        success(&output);
        let summary: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(summary["synthesis"]["resources"]["ff"], 8);
        assert!(
            !fs::read_to_string(root.join("synth.ys"))
                .unwrap()
                .contains(SOURCE)
        );
    }
    // Reports remain readable after the original sources have moved.
    fs::remove_file(p.0.join(SOURCE)).unwrap();
    success(&p.run("", &["report", "build"]));
    let mut invalid = json;
    invalid["bindings"][0]["sources"][1] = json!("../vendor.sv");
    p.write("bad.json", &invalid.to_string());
    failure(&p.run("", &["report", "bad.json"]));
}

#[test]
fn mismatched_unused_missing_duplicate_and_stale_bindings_are_rejected() {
    if !synth_test::available("verilator", "--version") {
        return;
    }
    let p = fixture();
    failure(&p.run("", &BUILD[..4]));
    let mut duplicate = BUILD.to_vec();
    duplicate.extend(["--binding", BINDING]);
    failure(&p.run("", &duplicate));
    p.write("top.syl", CLEAN);
    failure(&p.run("", BUILD));
    let declaration = fs::read_to_string(p.0.join("generated/Bias.syl")).unwrap();
    p.write("other/Bias.syl", &declaration);
    p.write("top.syl", &TOP.replace("generated.", "other."));
    let other = p.run("", BUILD);
    failure(&other);
    assert!(String::from_utf8_lossy(&other.stderr).contains("loaded Syl declaration"));
    p.write("top.syl", TOP);
    p.write(SOURCE, &format!("{VENDOR}\n"));
    let stale = p.run("", BUILD);
    failure(&stale);
    assert!(String::from_utf8_lossy(&stale.stderr).contains("stale binding"));
    assert!(!p.0.join("build").exists());
}

#[test]
fn all_binding_inputs_are_protected_before_any_publication() {
    if !synth_test::available("verilator", "--version") {
        return;
    }
    let p = fixture();
    let marker = p.write("build/external.0.sv", "previous build");
    let output = p.0.join("build/report.json");
    for name in [SOURCE, "generated/Bias.syl", "generated/Bias.sv", BINDING] {
        let path = p.0.join(name);
        let content = fs::read(&path).unwrap();
        fs::hard_link(&path, &output).unwrap();
        failure(&p.run("", BUILD));
        assert_eq!(fs::read(&path).unwrap(), content);
        assert_eq!(fs::read_to_string(&marker).unwrap(), "previous build");
        fs::remove_file(&output).unwrap();
    }
}

#[test]
fn shared_sources_keep_binding_order_and_contradictory_orders_fail() {
    if !synth_test::available("verilator", "--version") {
        return;
    }
    let p = TestProject::new();
    p.write(
        "vendor.sv",
        "module Vendor(input a, output y); assign y = ~a; endmodule\n",
    );
    p.write(
        "helper.sv",
        "module Helper(input a, output y); assign y = a; endmodule\n",
    );
    let import = |name, sources: [&str; 2]| {
        let mut args = vec![
            "import-sv",
            "--top",
            "Vendor",
            "--name",
            name,
            "--out-dir",
            "generated",
        ];
        args.extend(sources);
        success(&p.run("", &args));
    };
    // Distinct imports can name the same file by either hard link.
    fs::hard_link(p.0.join("vendor.sv"), p.0.join("alias.sv")).unwrap();
    import("Left", ["vendor.sv", "helper.sv"]);
    import("Right", ["alias.sv", "helper.sv"]);
    p.write(
        "top.syl",
        r#"use generated.Left.Left
use generated.Right.Right
cell Top(a: in Bit, y: out Bit, z: out Bit) {
    let left = place Left(a: a, y: y)
    let right = place Right(a: a, y: z)
}
"#,
    );
    let mut args = [
        "build",
        "--top",
        "Top",
        "top.syl",
        "--json",
        "--binding",
        "generated/Right.json",
        "--binding",
        "generated/Left.json",
    ];
    let first = p.run("", &args);
    success(&first);
    let json: Value = serde_json::from_slice(&first.stdout).unwrap();
    assert_eq!(json["filelist"].as_array().unwrap().len(), 5);
    let bindings = json["bindings"].as_array().unwrap();
    assert_eq!(bindings.len(), 2);
    for (i, binding) in bindings.iter().enumerate() {
        let sources = binding["sources"].as_array().unwrap();
        assert_eq!(sources.len(), 3);
        assert_eq!(sources[0], "external.0.sv");
        assert_eq!(sources[1], "external.1.sv");
        assert_eq!(sources[2], format!("external.{}.sv", i + 2));
        let adapter = format!("generated/{}.sv", binding["cell"].as_str().unwrap());
        let staged = p.0.join("build").join(sources[2].as_str().unwrap());
        assert_eq!(
            fs::read(staged).unwrap(),
            fs::read(p.0.join(adapter)).unwrap()
        );
    }
    success(
        &Command::new("verilator")
            .current_dir(p.0.join("build"))
            .args([
                "--lint-only",
                "--sv",
                "--top-module",
                "Top",
                "-f",
                "filelist.f",
            ])
            .output()
            .unwrap(),
    );
    args.swap(6, 8);
    let second = p.run("", &args);
    success(&second);
    assert_eq!(first.stdout, second.stdout);
    import("Left", ["helper.sv", "vendor.sv"]);
    let conflict = p.run("", &args);
    failure(&conflict);
    assert!(
        String::from_utf8_lossy(&conflict.stderr).contains("conflicting SV compilation orders")
    );
    assert_eq!(
        fs::read(p.0.join("build/report.json")).unwrap(),
        first.stdout
    );
}
