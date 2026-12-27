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
