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

fn installed_sylc(project: &TestProject) -> PathBuf {
    let binary = Path::new(env!("CARGO_BIN_EXE_sylc"));
    let installed = project.0.join(binary.file_name().unwrap());
    if fs::hard_link(binary, &installed).is_err() {
        fs::copy(binary, &installed).unwrap();
    }
    installed
}

fn run_installed(project: &TestProject, installed: &Path, args: &[&str]) -> Output {
    let mut command = Command::new(installed);
    command
        .current_dir(&project.0)
        .env_remove("SYL_STD_ROOT")
        .args(args);
    // If the temp directory is a different filesystem, the binary was copied.
    // A concurrent test's fork can briefly inherit the writer until exec.
    let mut retries = 5;
    loop {
        match command.output() {
            Err(e) if e.kind() == std::io::ErrorKind::ExecutableFileBusy && retries > 0 => {
                retries -= 1;
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            result => return result.unwrap(),
        }
    }
}

#[test]
fn installed_diagnostics_keep_embedded_locations_after_exit() {
    let project = TestProject::new();
    let installed = installed_sylc(&project);
    project.write(
        "top.syl",
        "use std.fifo.CheckAsyncFifo\ncell Top() { inplace CheckAsyncFifo<6, 3>() }\n",
    );
    let run = |extra: &[&str]| {
        let mut args = vec!["check", "top.syl"];
        args.extend_from_slice(extra);
        let output = run_installed(&project, &installed, &args);
        failure(&output);
        output
    };
    let json = ["--diagnostics-format=json"];
    let first = run(&json);
    assert_eq!(first.stderr, run(&json).stderr);
    let location = &report(&first)["diagnostics"][0]["location"];
    let uri = location["uri"].as_str().unwrap();
    assert!(
        uri.starts_with("syl-std:///") && uri.ends_with("/fifo.syl"),
        "{uri}"
    );
    assert_eq!(location["file"], uri);
    assert!(String::from_utf8(run(&[]).stderr).unwrap().contains(uri));

    // Even a byte-identical installed library keeps its real, persistent URI.
    let std_root = concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples/std");
    let explicit = run(&[json[0], "--std-root", std_root]);
    let report = report(&explicit);
    let own_uri = report["diagnostics"][0]["location"]["uri"]
        .as_str()
        .unwrap();
    assert!(
        own_uri.starts_with("file:") && own_uri.ends_with("/fifo.syl"),
        "{own_uri}"
    );
}

#[test]
fn installed_rtl_and_source_map_survive_repeated_std_extraction() {
    let project = TestProject::new();
    let installed = installed_sylc(&project);
    project.write(
        "top.syl",
        r#"use std.pulse.RisingEdgeDetector
cell Edge<D: Domain>(clk: in Clock<D>, rst: in Reset<D>, level: in Bit, pulse: out Bit) {
    place RisingEdgeDetector<D>(clk: clk, rst: rst, level: level, rising: pulse)
}
"#,
    );
    let emit = || {
        let output = run_installed(
            &project,
            &installed,
            &[
                "emit",
                "top.syl",
                "--top",
                "Edge",
                "--source-comments",
                "--source-map",
                "map.json",
                "--out",
                "edge.sv",
            ],
        );
        success(&output);
        let read = |name: &str| fs::read_to_string(project.0.join(name)).unwrap();
        (read("edge.sv"), read("map.json"))
    };
    let first = emit();
    assert_eq!(first, emit());
    let (rtl, json) = first;
    let map: Value = serde_json::from_str(&json).unwrap();
    let sources = map["sources"].as_array().unwrap();
    assert_eq!(sources.len(), 2);
    let asset = sources
        .iter()
        .find(|s| s.get("embedded_text").is_some())
        .unwrap();
    let identity = format!("syl-std:///{}/pulse.syl", asset["sha256"].as_str().unwrap());
    assert_eq!(asset["uri"], identity);
    assert!(
        asset["embedded_text"]
            .as_str()
            .unwrap()
            .contains("cell RisingEdgeDetector")
    );
    assert!(rtl.contains(&identity));
    let local = sources.iter().find(|s| s["uri"] != identity).unwrap();
    assert!(local["uri"].as_str().unwrap().starts_with("file:"));
    assert!(local.get("embedded_text").is_none());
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

#[cfg(unix)]
#[test]
fn emit_many_inputs_with_a_low_descriptor_limit() {
    let project = TestProject::new();
    for index in 0..300 {
        project.write(
            &format!("src/module{index:03}.syl"),
            &format!("cell Cell{index:03}() {{}}\n"),
        );
    }
    let emit = |option: &str, output: &str| {
        // Restrict only this compiler process, never the parallel test runner.
        Command::new("sh")
            .current_dir(&project.0)
            .args(["-c", r#"ulimit -n 256 && exec "$@""#, "emit-test"])
            .arg(env!("CARGO_BIN_EXE_sylc"))
            .args([
                "emit",
                "--no-std",
                "--diagnostics-format",
                "json",
                option,
                output,
                "src",
            ])
            .output()
            .unwrap()
    };
    project.write("old.sv", "stale\n");
    for file in ["new.sv", "old.sv"] {
        success(&emit("--out", file));
        let output = fs::read_to_string(project.0.join(file)).unwrap();
        assert_eq!(output.matches("module Cell").count(), 300);
        assert!(!output.contains("stale"));
    }
    // Repeating emission also exercises write probes for every existing file.
    success(&emit("--out-dir", "generated"));
    success(&emit("--out-dir", "generated"));
    let list = fs::read_to_string(project.0.join("generated/filelist.f")).unwrap();
    assert_eq!(list.lines().count(), 300);

    let collision = emit("--out", "src/module000.syl");
    failure(&collision);
    assert_eq!(report(&collision)["diagnostics"][0]["code"], "E_CLI");
    assert_eq!(
        fs::read_to_string(project.0.join("src/module000.syl")).unwrap(),
        "cell Cell000() {}\n"
    );
}

#[cfg(unix)]
#[test]
fn emit_replaces_a_write_only_output_without_read_access() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    let project = TestProject::new();
    project.write("top.syl", CLEAN);
    let path = project.write("old.sv", &"stale\n".repeat(1000));
    fs::set_permissions(&path, fs::Permissions::from_mode(0o200)).unwrap();
    let before = fs::metadata(&path).unwrap();
    let result = project.run("", &["emit", "--no-std", "--out", "old.sv", "top.syl"]);
    let after = fs::metadata(&path).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();

    success(&result);
    assert_eq!((before.dev(), before.ino()), (after.dev(), after.ino()));
    assert_eq!(after.mode() & 0o777, 0o200);
    let output = fs::read_to_string(path).unwrap();
    assert!(output.contains("module Top"));
    assert!(!output.contains("stale"));
}
