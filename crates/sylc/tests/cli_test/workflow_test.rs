use super::*;

#[test]
fn emit_never_truncates_sources_imports_or_manifest_even_through_aliases() {
    let project = TestProject::new();
    let top = "use types.Flag\ncell Top(a: in Flag, y: out Bit) { y := a.data }\n";
    let types = "bundle Flag { data: Bit }\n";
    let src = project.write("top.syl", top);
    let imported = project.write("types.syl", types);
    project.write("syl.toml", "");
    fs::hard_link(&imported, project.0.join("alias.sv")).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&src, project.0.join("linked.sv")).unwrap();
    for out in [
        "./top.syl",
        "types.syl",
        "alias.sv",
        "syl.toml",
        #[cfg(unix)]
        "linked.sv",
    ] {
        let result = project.run(".", &["emit", "--out", out, "top.syl"]);
        failure(&result);
        assert!(String::from_utf8_lossy(&result.stderr).contains("overwrite input"));
    }
    failure(&project.run(
        ".",
        &[
            "emit",
            "--out-dir",
            "sv",
            "--filelist",
            "alias.sv",
            "top.syl",
        ],
    ));
    assert!(!project.0.join("sv/Top.sv").exists());
    fs::hard_link(&src, project.0.join("sv/Top.sv")).unwrap();
    failure(&project.run(".", &["emit", "--out-dir", "sv", "top.syl"]));
    assert_eq!(fs::read_to_string(src).unwrap(), top);
    assert_eq!(fs::read_to_string(imported).unwrap(), types);
}

#[test]
fn standard_library_discovery_and_isolation() {
    let p = TestProject::new();
    p.write("examples/std/probe.syl", "bundle Packet { valid: Bit }\n");
    p.write("top.syl", "use std.probe.Packet\ncell Top() {}\n");
    let check = |args: &[&str], env: Option<&Path>| {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_sylc"));
        cmd.current_dir(&p.0).args(args).env_remove("SYL_STD_ROOT");
        if let Some(root) = env {
            cmd.env("SYL_STD_ROOT", root);
        }
        cmd.output().unwrap()
    };
    success(&check(&["check", "top.syl"], None));
    failure(&check(&["check", "--no-std", "top.syl"], None));
    p.write("syl.toml", "[paths]\nworkspace_roots=['top.syl']\n");
    success(&check(&["check"], None));
    p.write("top.syl", "use std.fixture.Word\ncell Top(a: in Word) {}\n");
    p.write("lib/fixture.syl", "bundle Word { data: Bit }\n");
    success(&check(&["check", "top.syl"], Some(&p.0.join("lib"))));
    success(&check(
        &["check", "--std-root", "lib", "top.syl"],
        Some(&p.0.join("missing")),
    ));
}

#[test]
fn new_and_init_are_offline_and_refuse_overwrites() {
    for args in [&["init"][..], &["new", "demo"]] {
        let p = TestProject::new();
        let cwd = args.get(1).copied().unwrap_or(".");
        success(&p.run("", args));
        success(&p.run(cwd, &["check"]));
        success(&p.run(cwd, &["fmt", "--check"]));
        let test = p.run(cwd, &["test"]);
        success(&test);
        assert!(String::from_utf8_lossy(&test.stdout).contains("PASS TestCounter"));
        failure(&p.run("", args));
    }
}

#[test]
fn recursive_format_check_is_read_only_and_idempotent() {
    let p = TestProject::new();
    let file = p.write("src/nested/one.syl", CLEAN);
    p.write("two.syl", "cell   B( ) { }");
    failure(&p.run("", &["fmt", "--check", "src", "two.syl"]));
    assert_eq!(fs::read_to_string(&file).unwrap(), CLEAN);
    success(&p.run("", &["fmt", "src", "two.syl"]));
    success(&p.run("", &["fmt", "--check"]));
    assert!(fs::read_to_string(file).unwrap().contains("\n    y := a\n"));
}

#[test]
fn hardware_tests_run_all_cases_and_capture_logs_and_failure_cycles() {
    let p = TestProject::new();
    p.write(
        "cases.syl",
        r#"cell TestOk(clk: in Clock, rst: in Reset) { log("ok") }
cell test_bad(clk: in Clock, rst: in Reset) {
    reg count: UInt<8> reset(rst, 0)
    next count := count + 1
    assert(not (count eq 1), "bad {count:#x}")
}
cell TestInput(clk: in Clock, a: in Bit) {}
cell Other(clk: in Clock) { log("skip") }
"#,
    );
    let output = p.run(
        "",
        &[
            "test",
            "cases.syl",
            "--cycles",
            "3",
            "--reset-cycles",
            "2",
            "--json",
        ],
    );
    assert_eq!(output.status.code(), Some(1));
    let result: Value = serde_json::from_slice(&output.stdout)
        .unwrap_or_else(|_| panic!("{}", String::from_utf8_lossy(&output.stderr)));
    assert_eq!(result["passed"], 1, "{result}");
    assert_eq!(result["failed"], 2, "{result}");
    let case = |name: &str| {
        result["tests"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["name"] == name)
            .unwrap()
    };
    assert_eq!(case("TestOk")["cycles"], 5);
    assert!(!case("TestOk")["logs"].as_array().unwrap().is_empty());
    assert_eq!(case("test_bad")["failure_cycle"], 4);
    assert!(
        case("test_bad")["message"]
            .as_str()
            .unwrap()
            .contains("bad 0x01")
    );
    assert!(
        case("TestInput")["message"]
            .as_str()
            .unwrap()
            .contains("undriven")
    );
    success(&p.run("", &["test", "--filter", "Ok", "cases.syl"]));
}

#[test]
fn readonly_source_and_hard_links_are_rejected_before_opening_any_output_for_write() {
    let p = TestProject::new();
    let src = p.write("top.syl", CLEAN);
    let alias = p.0.join("alias.sv");
    fs::hard_link(&src, &alias).unwrap();
    let module = p.write("sv/Top.sv", "old output");
    let permissions = |path: &Path| fs::metadata(path).unwrap().permissions();
    let original = [permissions(&src), permissions(&module)];
    for path in [&src, &module] {
        let mut readonly = permissions(path);
        readonly.set_readonly(true);
        fs::set_permissions(path, readonly).unwrap();
    }
    let check = |output: &[&str]| {
        let mut args = vec!["emit", "--no-std", "--diagnostics-format", "json"];
        args.extend_from_slice(output);
        args.push("top.syl");
        p.run(".", &args)
    };
    let results = [
        check(&["--out", "top.syl"]),
        check(&["--out", "alias.sv"]),
        check(&["--out-dir", "sv", "--filelist", "alias.sv"]),
    ];
    for (path, permissions) in [&src, &module].into_iter().zip(original) {
        fs::set_permissions(path, permissions).unwrap();
    }
    for output in results {
        failure(&output);
        let diagnostic = &report(&output)["diagnostics"][0];
        assert_eq!(diagnostic["code"], "E_CLI", "{diagnostic}");
        assert!(
            diagnostic["message"]
                .as_str()
                .unwrap()
                .contains("overwrite input")
        );
    }
    assert_eq!(fs::read_to_string(&src).unwrap(), CLEAN);
    assert_eq!(fs::read_to_string(alias).unwrap(), CLEAN);
    assert_eq!(fs::read_to_string(module).unwrap(), "old output");
}
