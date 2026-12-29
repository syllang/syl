use super::*;

const MANIFEST: &str = r#"schema_version = 1
[dependencies]
logic = { path = "vendor/logic IP", package = "my_logic", version = "1.2.3" }
"#;

const DEPENDENCY: &str = r#"schema_version = 1
[project]
name = "my_logic"
version = "1.2.3"
exports = ["types"]
[dependencies]
bits = { path = "../bits" }
[ip]
files = ["Vendor.sv"]
"#;
const TOP: &str = "use logic.types.Forward\ncell Top(a: in Bit, y: out Bit) {\n let result = place Forward(a: a)\n y := result\n}\n";

fn fixture() -> TestProject {
    let p = TestProject::new();
    p.write("syl.toml", MANIFEST);
    p.write("top.syl", TOP);
    p.write("vendor/logic IP/syl.toml", DEPENDENCY);
    p.write(
        "vendor/logic IP/types.syl",
        "use bits.wires.Invert\ncell Forward(a: in Bit) -> y: Bit {\n let result = place Invert(a: a)\n y := result\n}\n",
    );
    p.write("vendor/logic IP/unused.syl", "cell   Unused( ) { }");
    p.write("vendor/logic IP/Vendor.sv", "module Vendor; endmodule\n");
    p.write(
        "vendor/bits/syl.toml",
        "[project]\nname='bits'\nversion='1.0.0'\n",
    );
    p.write(
        "vendor/bits/wires.syl",
        "cell Invert(a: in Bit) -> y: Bit { y := not a }\n",
    );
    fs::create_dir_all(p.0.join("nested")).unwrap();
    p
}

#[test]
fn deps_are_explicit_offline_relocatable_and_shared_by_emit_and_check() {
    let p = fixture();
    let lock = p.0.join("syl.lock");
    for command in ["check", "emit", "deps"] {
        let output = p.run("nested", &[command, "--diagnostics-format", "json"]);
        failure(&output);
        assert_eq!(
            report(&output)["diagnostics"][0]["code"],
            "E_DEPENDENCY_LOCK"
        );
        assert!(!lock.exists());
    }
    let update = p.run(
        "nested",
        &["deps", "update", "--json", "--diagnostics-format", "json"],
    );
    success(&update);
    assert_eq!(report(&update)["diagnostics"], json!([]));
    let graph: Value = serde_json::from_slice(&update.stdout).unwrap();
    assert_eq!(graph["schema_version"], 1);
    assert_eq!(graph["dependencies"]["logic"], "my_logic");
    assert_eq!(graph["packages"][0]["name"], "bits");
    assert_eq!(graph["packages"][1]["dependencies"]["bits"], "bits");
    assert_eq!(graph["packages"][1]["exports"], json!(["types"]));
    assert_eq!(graph["packages"][1]["path"], "vendor/logic IP");
    assert_eq!(
        graph["packages"][1]["ip_files"]["Vendor.sv"]
            .as_str()
            .unwrap()
            .len(),
        64
    );
    assert!(!String::from_utf8_lossy(&update.stdout).contains(p.0.to_str().unwrap()));
    let bytes = fs::read(&lock).unwrap();
    for args in [
        &["deps", "--json"][..],
        &["deps", "check", "--manifest", "syl.toml", "--json"],
        &["--manifest", "syl.toml", "deps", "update", "--json"],
    ] {
        let check = p.run("", args);
        success(&check);
        assert_eq!(check.stdout, update.stdout);
        assert_eq!(fs::read(&lock).unwrap(), bytes);
    }
    success(&p.run("", &["check", "--no-std", "--package-root", "vendor/bits"]));
    let result = p.run("", &["emit"]);
    success(&result);
    assert!(
        String::from_utf8(result.stdout)
            .unwrap()
            .contains("module Top")
    );
    let moved = fixture();
    fs::write(moved.0.join("syl.lock"), &bytes).unwrap();
    success(&moved.run("nested", &["check"]));
    moved.write(
        "vendor/bits/wires.syl",
        "cell Invert(a: in Bit) -> y: Bit { y := not a }\n\n",
    );
    let stale = moved.run("", &["check", "--diagnostics-format", "json"]);
    failure(&stale);
    assert_eq!(
        report(&stale)["diagnostics"][0]["code"],
        "E_DEPENDENCY_LOCK"
    );
    assert_eq!(fs::read(moved.0.join("syl.lock")).unwrap(), bytes);
    success(&moved.run("", &["deps", "update"]));
    success(&moved.run("", &["check"]));
}

#[test]
fn instance_pins_both_analyzed_sources_and_the_complete_dependency_lock() {
    let source = fixture();
    success(&source.run("", &["deps", "update"]));
    let export = ["instance", "--top", "Top"];
    let original = source.run("", &export);
    success(&original);
    let instance: Value = serde_json::from_slice(&original.stdout).unwrap();
    let inputs = instance["inputs"].as_array().unwrap();
    for (kind, path) in [
        ("dependency", "vendor/logic IP/types.syl"),
        ("dependency", "vendor/bits/wires.syl"),
        ("dependency_lock", "syl.lock"),
        ("manifest", "syl.toml"),
        ("source", "top.syl"),
    ] {
        assert!(
            inputs
                .iter()
                .any(|pin| pin["kind"] == kind && pin["path"] == path),
            "{path}: {inputs:?}"
        );
    }
    for (path, change) in [
        ("vendor/logic IP/unused.syl", "cell Unused() { }\n"),
        (
            "vendor/logic IP/Vendor.sv",
            "module Vendor; endmodule\n// new IP\n",
        ),
    ] {
        let moved = fixture();
        success(&moved.run("nested", &["deps", "update"]));
        let copy = moved.run("nested", &export);
        success(&copy);
        assert_eq!(copy.stdout, original.stdout);
        moved.write("instance.json", &instance.to_string());
        let check = [
            "check",
            "--instance",
            "instance.json",
            "--diagnostics-format=json",
        ];
        success(&moved.run("", &check));
        moved.write(path, change);
        success(&moved.run("", &["deps", "update"]));
        success(&moved.run("", &["check"]));
        let stale = moved.run("", &check);
        failure(&stale);
        assert!(
            report(&stale)["diagnostics"][0]["message"]
                .as_str()
                .unwrap()
                .contains("syl.lock")
        );
    }
}

#[test]
fn locked_inputs_and_aliases_are_protected_including_unreferenced_packages_and_ip() {
    let p = fixture();
    success(&p.run("", &["deps", "update"]));
    let original = fs::read(p.0.join("vendor/logic IP/unused.syl")).unwrap();
    success(&p.run("", &["fmt"]));
    assert_eq!(
        fs::read(p.0.join("vendor/logic IP/unused.syl")).unwrap(),
        original
    );
    success(&p.run("", &["fmt", "--check"]));
    for path in [
        "syl.lock",
        "vendor/logic IP/syl.toml",
        "vendor/logic IP/unused.syl",
        "vendor/logic IP/Vendor.sv",
        "vendor/bits/wires.syl",
    ] {
        let bytes = fs::read(p.0.join(path)).unwrap();
        let alias = p.0.join("alias.sv");
        fs::hard_link(p.0.join(path), &alias).unwrap();
        for dest in [path, "alias.sv"] {
            let out = p.run("", &["emit", "--out", dest]);
            failure(&out);
            assert!(
                String::from_utf8_lossy(&out.stderr).contains("overwrite input"),
                "{out:?}"
            );
        }
        fs::remove_file(alias).unwrap();
        assert_eq!(fs::read(p.0.join(path)).unwrap(), bytes);
    }
    fs::hard_link(
        p.0.join("vendor/logic IP/unused.syl"),
        p.0.join("alias.syl"),
    )
    .unwrap();
    let fmt = p.run("", &["fmt"]);
    failure(&fmt);
    assert_eq!(
        fs::read(p.0.join("vendor/logic IP/unused.syl")).unwrap(),
        original
    );
}

#[test]
fn test_discovery_skips_tests_from_transitively_loaded_packages() {
    let p = fixture();
    p.write(
        "vendor/bits/wires.syl",
        "cell Invert(a: in Bit) -> y: Bit { y := not a }\ncell TestInternal(clk: in Clock, undriven: in Bit) {}\n",
    );
    p.write(
        "tests.syl",
        "cell TestLocal(clk: in Clock) { log(\"ok\") }\n",
    );
    success(&p.run("", &["deps", "update"]));
    let output = p.run("", &["test", "--json"]);
    success(&output);
    let result: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(result["tests"].as_array().unwrap().len(), 1);
    assert_eq!(result["tests"][0]["name"], "TestLocal");
}

#[test]
fn deps_reports_machine_readable_cycles_revisions_and_visibility_errors() {
    let p = fixture();
    success(&p.run("", &["deps", "update"]));
    let error = |cmd: &[&str], code: &str| {
        let mut args = cmd.to_vec();
        args.extend(["--diagnostics-format", "json"]);
        let output = p.run("", &args);
        failure(&output);
        assert_eq!(
            report(&output)["diagnostics"][0]["code"],
            code,
            "{output:?}"
        );
    };
    p.write("top.syl", "use logic.unused.Unused\n");
    error(&["check"], "E_IMPORT_VISIBILITY");
    p.write("top.syl", "use bits.wires.Invert\n");
    error(&["check"], "E_IMPORT_VISIBILITY");
    p.write("syl.toml", &MANIFEST.replace("1.2.3", "1.2.4"));
    error(&["deps", "update", "--json"], "E_DEPENDENCY_CONFLICT");
    p.write("syl.toml", MANIFEST);
    p.write("vendor/bits/syl.toml", "schema_version=1\n[project]\nname='bits'\nversion='1.0.0'\n[dependencies]\nmy_logic={path='../logic IP'}\n");
    error(&["deps", "check", "--json"], "E_DEPENDENCY_CYCLE");
}

fn blocked(project: &TestProject, args: &[&str], code: &str) {
    let mut command = args.to_vec();
    command.extend(["--diagnostics-format", "json"]);
    let result = project.run("", &command);
    failure(&result);
    let diagnostics = report(&result);
    let error = &diagnostics["diagnostics"][0];
    assert_eq!(error["code"], code, "{command:?} {diagnostics}");
    assert!(
        error["message"].as_str().unwrap().contains("input"),
        "{command:?} {diagnostics}"
    );
}

#[test]
fn every_project_writer_preflights_unloaded_package_inputs_and_conditional_outputs() {
    let p = fixture();
    p.write("top.syl", CLEAN);
    p.write(
        "plan.json",
        r#"{"schema_version":1,"top":"Top","steps":[{"drive":{"a":1},"expect":{"y":1}}]}"#,
    );
    p.write(
        "model_top.syl",
        "extern cell External(d:in Bit, y:out Bit)\ncell ModelTop(d:in Bit, y:out Bit) { let ip = place External(d:d, y:y) }\n",
    );
    p.write(
        "model_test.py",
        "from pathlib import Path\nPath(__file__).with_suffix('.started').touch()\n",
    );
    let old = p.write("preserve.json", "previous run");
    p.write("syl.toml", &format!("{MANIFEST}[ip]\nfiles=['pins.bin']\n"));
    fs::write(p.0.join("pins.bin"), [0xff, 0x00, 0x01]).unwrap();
    success(&p.run("", &["deps", "update", "--offline"]));
    let alias = p.0.join("alias.out");
    for input in [
        "syl.toml",
        "syl.lock",
        "pins.bin",
        "vendor/logic IP/syl.toml",
        "vendor/logic IP/unused.syl",
        "vendor/logic IP/Vendor.sv",
        "vendor/bits/wires.syl",
    ] {
        let bytes = fs::read(p.0.join(input)).unwrap();
        fs::hard_link(p.0.join(input), &alias).unwrap();
        for args in [
            &[
                "emit",
                "top.syl",
                "--top",
                "Top",
                "--out",
                "preserve.json",
                "--source-map",
                "alias.out",
            ][..],
            &[
                "build",
                "top.syl",
                "--top",
                "Top",
                "--source-map",
                "alias.out",
            ],
            &[
                "test",
                "top.syl",
                "--plan",
                "plan.json",
                "--replay",
                "alias.out",
            ],
            &[
                "test",
                "top.syl",
                "--plan",
                "plan.json",
                "--replay",
                "preserve.json",
                "--failure-vcd",
                "alias.out",
            ],
        ] {
            blocked(&p, args, "E_CLI");
        }
        for args in [
            &["sim", "top.syl", "--top", "Top", "--vcd", "alias.out"][..],
            &[
                "sim",
                "top.syl",
                "--top",
                "Top",
                "--batch",
                "1",
                "--replay-vcd",
                "alias.out",
            ],
            &[
                "sim",
                "model_top.syl",
                "--top",
                "ModelTop",
                "--extern-model",
                "ModelTop.ip=model_test.py",
                "--vcd",
                "alias.out",
            ],
        ] {
            blocked(&p, args, "E_SIM");
        }
        assert_eq!(fs::read(&alias).unwrap(), bytes, "{input}");
        assert_eq!(fs::read_to_string(&old).unwrap(), "previous run");
        assert!(!p.0.join("model_test.started").exists());
        assert!(!p.0.join("build/Top.sv").exists());
        assert!(!p.0.join("build/report.json").exists());
        fs::remove_file(&alias).unwrap();
    }
}

#[test]
fn synthesis_protects_an_unreferenced_locked_ip_alias_before_publishing() {
    if !super::synth_test::available("yosys", "-V") {
        return;
    }
    let p = fixture();
    p.write("top.syl", CLEAN);
    success(&p.run("", &["deps", "update", "--offline"]));
    let prior = p.write("build/report.json", "previous report");
    let ip = p.0.join("vendor/logic IP/Vendor.sv");
    let bytes = fs::read(&ip).unwrap();
    fs::hard_link(&ip, p.0.join("build/netlist.json")).unwrap();
    blocked(&p, &["synth", "top.syl", "--top", "Top"], "E_CLI");
    assert_eq!(fs::read(&ip).unwrap(), bytes);
    assert_eq!(fs::read_to_string(prior).unwrap(), "previous report");
    assert!(!p.0.join("build/Top.sv").exists());
}

#[test]
fn nested_legacy_package_roots_support_short_and_qualified_paths() {
    let p = TestProject::new();
    let source = "use pkg.Item\ncell Top(a: in Item, y: out Bit) { y := a.data }\n";
    p.write("src/top.syl", source);
    p.write("packages/pkg.syl", "bundle Item { data: Bit }\n");
    success(&p.run("", &["check", "--package-root", "packages", "src/top.syl"]));
    p.write(
        "syl.toml",
        "[paths]\nworkspace_roots=['.']\npackage_roots=['packages']\n",
    );
    success(&p.run("", &["check"]));
    p.write(
        "src/other.syl",
        "use packages.pkg.Item\ncell Other(a: in Item, y: out Bit) { y := a.data }\n",
    );
    success(&p.run("", &["emit", "--top", "Top"]));
    success(&p.run("", &["emit", "--top", "Other"]));
    // A local workspace file still takes precedence over a search root.
    p.write("pkg.syl", "bundle Item { local_field: Bit }\n");
    p.write("src/top.syl", &source.replace("a.data", "a.local_field"));
    success(&p.run("", &["check"]));
}

#[test]
fn csr_preflights_the_last_artifact_against_locked_ip_before_writing_any_output() {
    let p = fixture();
    p.write(
        "led.toml",
        r#"schema_version = 1
name = "LedCsr"
address_width = 8
data_width = 32

[[registers]]
name = "control"
offset = 0
fields = [{name = "enable", lsb = 0, width = 1, access = "rw", reset = 0}]
"#,
    );
    success(&p.run("", &["deps", "update", "--offline"]));
    let ip = p.0.join("vendor/logic IP/Vendor.sv");
    let bytes = fs::read(&ip).unwrap();
    let prior = p.write("out/LedCsr.syl", "previous hardware");
    let reference = p.0.join("out/LedCsr.md");
    fs::hard_link(&ip, &reference).unwrap();
    let args = ["csr", "led.toml", "--out-dir", "out"];
    blocked(&p, &args, "E_CLI");
    assert_eq!(fs::read(&ip).unwrap(), bytes);
    assert_eq!(fs::read_to_string(&prior).unwrap(), "previous hardware");
    assert!(!p.0.join("out/LedCsr.h").exists());
    assert!(!p.0.join("out/LedCsr.rs").exists());

    fs::remove_file(&reference).unwrap();
    success(&p.run("", &args));
    assert!(fs::read_to_string(reference).unwrap().contains("LedCsr"));
    assert_eq!(fs::read(&ip).unwrap(), bytes);
}
