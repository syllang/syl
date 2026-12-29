use super::*;

#[test]
fn filelist_errors_leave_the_entire_bundle_untouched() {
    let project = TestProject::new();
    project.write(
        "top.syl",
        "cell Child() {}\ncell Top() { let child = place Child() }\n",
    );
    let previous = project.write("sv/Top.sv", "previous");
    fs::create_dir(project.0.join("directory")).unwrap();
    fs::hard_link(&previous, project.0.join("alias.f")).unwrap();
    for (path, code) in [
        ("directory", "E_IO"),
        ("missing.f/", "E_IO"),
        ("missing.f/.", "E_IO"),
        ("alias.f", "E_CLI"),
        ("sv/./Top.sv", "E_CLI"),
    ] {
        let result = project.run(
            ".",
            &[
                "--diagnostics-format=json",
                "emit",
                "--out-dir",
                "sv",
                "--filelist",
                path,
                "top.syl",
            ],
        );
        failure(&result);
        assert_eq!(report(&result)["diagnostics"][0]["code"], code, "{path}");
        assert_eq!(fs::read_to_string(&previous).unwrap(), "previous");
        assert!(!project.0.join("sv/Child.sv").exists());
        assert!(!project.0.join("missing.f").exists());
    }
}

#[test]
fn emit_protects_manifest_summaries_even_when_only_the_filelist_aliases_one() {
    let project = TestProject::new();
    project.write(
        "syl.toml",
        "[paths]\nworkspace_roots = ['src']\nopaque_summaries = ['summary.json']\n",
    );
    project.write("src/top.syl", CLEAN);
    let contents = r#"{"schema_version":1,"summaries":[]}"#;
    let summary = project.write("summary.json", contents);
    fs::hard_link(&summary, project.0.join("alias.sv")).unwrap();
    for args in [
        &["emit", "--out", "summary.json"][..],
        &["emit", "--out", "alias.sv"],
        &["--out-dir", "sv", "--filelist", "alias.sv"],
    ] {
        let result = project.run(".", &[&["--diagnostics-format=json"], args].concat());
        failure(&result);
        let diagnostic = &report(&result)["diagnostics"][0];
        assert_eq!(diagnostic["code"], "E_CLI", "{diagnostic}");
        assert!(
            diagnostic["message"]
                .as_str()
                .unwrap()
                .contains("summary.json")
        );
        assert_eq!(fs::read_to_string(&summary).unwrap(), contents);
        assert!(!project.0.join("sv/Top.sv").exists());
    }
}

#[test]
fn successful_batches_validate_but_never_create_or_truncate_replay_files() {
    let project = TestProject::new();
    let source = project.write("top.syl", CLEAN);
    let old = project.write("old.vcd", "old waveform");
    fs::hard_link(&source, project.0.join("alias.vcd")).unwrap();
    let simulate = |path| {
        project.run(
            ".",
            &[
                "--diagnostics-format=json",
                "sim",
                "top.syl",
                "--top",
                "Top",
                "--backend",
                "cpu-ref",
                "--replay-vcd",
                path,
            ],
        )
    };
    success(&simulate("old.vcd"));
    success(&simulate("new.vcd"));
    assert!(!project.0.join("new.vcd").exists());
    assert_eq!(fs::read_to_string(old).unwrap(), "old waveform");
    let collision = simulate("alias.vcd");
    failure(&collision);
    assert_eq!(report(&collision)["diagnostics"][0]["code"], "E_SIM");
    assert_eq!(fs::read_to_string(source).unwrap(), CLEAN);
}

#[test]
fn readonly_aliases_are_checked_before_direct_or_replay_wave_open() {
    let project = TestProject::new();
    let source = project.write("top.syl", CLEAN);
    fs::hard_link(&source, project.0.join("alias.vcd")).unwrap();
    let original = fs::metadata(&source).unwrap().permissions();
    let mut readonly = original.clone();
    readonly.set_readonly(true);
    fs::set_permissions(&source, readonly).unwrap();
    let results = ["--vcd", "--replay-vcd"].map(|flag| {
        project.run(
            ".",
            &[
                "sim",
                "top.syl",
                "--top",
                "Top",
                flag,
                "alias.vcd",
                "--diagnostics-format=json",
            ],
        )
    });
    fs::set_permissions(&source, original).unwrap();
    for result in results {
        failure(&result);
        let diagnostic = &report(&result)["diagnostics"][0];
        assert_eq!(diagnostic["code"], "E_SIM");
        assert!(
            diagnostic["message"]
                .as_str()
                .unwrap()
                .contains("refers to input")
        );
    }
    assert_eq!(fs::read_to_string(source).unwrap(), CLEAN);
}

#[test]
fn closed_stdout_reports_io_errors_without_corrupting_json_diagnostics() {
    let project = TestProject::new();
    project.write(
        "top.syl",
        r#"cell Plain(i:in Bit)->q:Bit {q:=i}
cell TestEcho(clk:in Clock) { log("sampled") }
cell Fault(clk:in Clock, i:in Bit) { log("before fault") assert(i and not i) }
cell Echo(d:in Bit)->y:Bit {y:=d}
cell Logged(clk:in Clock,d:in Bit)->y:Bit {log("sampled") y:=d}
"#,
    );
    project.write("echo.py", include_str!("model_peer_test.py"));
    project.write("clock_echo.py", include_str!("model_peer_test.py"));
    let run = |args: &[&str]| {
        let (reader, writer) = std::io::pipe().unwrap();
        drop(reader);
        let output = Command::new(env!("CARGO_BIN_EXE_sylc"))
            .current_dir(&project.0)
            .arg("--diagnostics-format=json")
            .args(args)
            .stdout(writer)
            .output()
            .unwrap();
        failure(&output);
        let parsed = report(&output);
        let diagnostic = &parsed["diagnostics"][0];
        assert_eq!(diagnostic["code"], "E_IO", "{args:?}: {parsed}");
        assert!(diagnostic["message"].as_str().unwrap().contains("stdout"));
        parsed
    };
    for args in [
        &["emit", "top.syl"][..],
        &["test", "top.syl"],
        &["test", "top.syl", "--json"],
        &["sim", "top.syl", "--top", "Plain"],
        &["sim", "top.syl", "--top", "Plain", "--backend", "cpu-ref"],
        &["sim", "top.syl", "--top", "TestEcho"],
        &[
            "sim",
            "top.syl",
            "--top",
            "Echo",
            "--reference-model",
            "echo.py",
        ],
    ] {
        run(args);
    }
    let mismatched = run(&[
        "sim",
        "top.syl",
        "--top",
        "Logged",
        "--reference-model",
        "clock_echo.py",
    ]);
    let mismatch = &mismatched["diagnostics"][1];
    assert_eq!(mismatch["code"], "E_SIM");
    assert!(
        mismatch["message"]
            .as_str()
            .unwrap()
            .contains("reference mismatch at Logged.y")
    );
    for command in [
        &["sim", "top.syl", "--top", "Fault"][..],
        &["sim", "top.syl", "--top", "Fault", "--backend", "cpu-ref"],
    ] {
        let fault = run(command);
        assert_eq!(fault["diagnostics"][1]["code"], "E_SIM", "{fault}");
        assert_eq!(fault["diagnostics"][1]["location"]["start_line"], 3);
    }
}

#[test]
fn unwritable_filelist_is_probed_before_replacing_existing_modules() {
    let project = TestProject::new();
    project.write("top.syl", CLEAN);
    let module = project.write("sv/Top.sv", "previous module");
    let filelist = project.write("sv/filelist.f", "previous filelist");
    let original = fs::metadata(&filelist).unwrap().permissions();
    let mut readonly = original.clone();
    readonly.set_readonly(true);
    fs::set_permissions(&filelist, readonly).unwrap();
    // Privileged users may still have write access despite the mode bits.
    let writable = fs::File::options().write(true).open(&filelist).is_ok();
    let result = project.run(
        ".",
        &[
            "--diagnostics-format=json",
            "emit",
            "--out-dir",
            "sv",
            "top.syl",
        ],
    );
    fs::set_permissions(&filelist, original).unwrap();
    if writable {
        success(&result);
    } else {
        failure(&result);
        assert_eq!(report(&result)["diagnostics"][0]["code"], "E_IO");
        assert_eq!(fs::read_to_string(module).unwrap(), "previous module");
        assert_eq!(fs::read_to_string(filelist).unwrap(), "previous filelist");
    }
}

#[test]
fn ambiguous_external_paths_fail_before_emission_but_work_with_local_filelists() {
    use std::ffi::OsString;
    #[cfg(unix)]
    use std::os::unix::ffi::OsStringExt;
    let project = TestProject::new();
    project.write("top.syl", CLEAN);
    let list = project.write("custom.f", "previous filelist");
    for name in [
        OsString::from("generated$HOME"),
        OsString::from("generated$(USER)"),
        #[cfg(unix)]
        OsString::from("generated\nextra"),
        #[cfg(unix)]
        OsString::from("generated\rnew"),
        #[cfg(unix)]
        OsString::from("generated\"quoted"),
        #[cfg(unix)]
        OsString::from_vec(b"generated-\xff".to_vec()),
    ] {
        let dir = project.0.join(&name);
        fs::create_dir_all(&dir).unwrap();
        let module = dir.join("Top.sv");
        fs::write(&module, "previous module").unwrap();
        let emit = |args: &[&str]| {
            Command::new(env!("CARGO_BIN_EXE_sylc"))
                .current_dir(&project.0)
                .args(["emit", "top.syl", "--diagnostics-format=json", "--out-dir"])
                .arg(&name)
                .args(args)
                .output()
                .unwrap()
        };
        let result = emit(&["--filelist", "custom.f"]);
        failure(&result);
        let diagnostic = &report(&result)["diagnostics"][0];
        assert_eq!(diagnostic["code"], "E_CLI", "{diagnostic}");
        assert!(
            diagnostic["message"]
                .as_str()
                .unwrap()
                .contains("external filelist")
        );
        assert_eq!(fs::read_to_string(&list).unwrap(), "previous filelist");
        assert_eq!(fs::read_to_string(&module).unwrap(), "previous module");
        success(&emit(&[]));
        assert_eq!(
            fs::read_to_string(dir.join("filelist.f")).unwrap(),
            "Top.sv\n"
        );
        assert!(fs::read_to_string(&module).unwrap().contains("module Top"));
    }
}

#[cfg(unix)]
#[test]
fn filelist_round_trips_literal_backslashes_and_comment_delimiters() {
    let project = TestProject::new();
    project.write("top.syl", CLEAN);
    for (path, encoded) in [
        (r"generated\sv with spaces", r"generated\\sv with spaces"),
        ("*wild", r"\*wild"),
        ("*with spaces*", r"\*with spaces\*"),
    ] {
        success(&project.run(
            ".",
            &[
                "emit",
                "top.syl",
                "--out-dir",
                path,
                "--filelist",
                "custom.f",
            ],
        ));
        let contents = fs::read_to_string(project.0.join("custom.f")).unwrap();
        assert!(contents.contains(encoded), "{contents}");
        lint_filelist(&project.0, "custom.f");
    }
}

#[cfg(unix)]
#[test]
fn inaccessible_new_bundle_members_leave_existing_and_new_files_untouched() {
    use std::os::unix::fs::{PermissionsExt, symlink};

    let project = TestProject::new();
    project.write("top.syl", CLEAN);
    let module = project.write("sv/Top.sv", "previous module");
    let list = project.write("sv/filelist.f", "previous list");
    let maps = project.0.join("maps");
    fs::create_dir(&maps).unwrap();
    symlink("maps/new.json", project.0.join("redirect.json")).unwrap();
    let original = fs::metadata(&maps).unwrap().permissions();
    fs::set_permissions(&maps, fs::Permissions::from_mode(0o555)).unwrap();
    // Privileged processes can still create files in a mode-0555 directory.
    let probe = maps.join("probe");
    if fs::File::create_new(&probe).is_ok() {
        fs::remove_file(probe).unwrap();
        fs::set_permissions(maps, original).unwrap();
        return;
    }
    let emit = |outputs: &[&str]| {
        project.run(
            ".",
            &[&["--diagnostics-format=json", "emit", "top.syl"], outputs].concat(),
        )
    };
    for args in [
        &["--out-dir", "sv", "--source-map", "maps/new.json"][..],
        &["--out-dir", "sv", "--filelist", "maps/new.f"],
        &["--out", "sv/Top.sv", "--source-map", "redirect.json"],
        &[
            "--out-dir",
            "sv",
            "--filelist",
            "new.f",
            "--source-map",
            "maps/new.json",
        ],
        &["--out", "new.sv", "--source-map", "maps/new.json"],
    ] {
        let result = emit(args);
        failure(&result);
        let diagnostic = &report(&result)["diagnostics"][0];
        assert_eq!(diagnostic["code"], "E_IO", "{args:?}");
        assert!(
            diagnostic["message"]
                .as_str()
                .unwrap()
                .contains("maps/new."),
            "{diagnostic}"
        );
        assert_eq!(fs::read_to_string(&module).unwrap(), "previous module");
        assert_eq!(fs::read_to_string(&list).unwrap(), "previous list");
        assert!(!project.0.join("new.f").exists());
        assert!(!project.0.join("new.sv").exists());
        assert!(project.0.join("redirect.json").is_symlink());
        assert_eq!(fs::read_dir(&maps).unwrap().count(), 0);
    }
    fs::set_permissions(maps, original).unwrap();
}

#[cfg(unix)]
#[test]
fn writable_existing_outputs_do_not_require_create_access_to_their_directory() {
    use std::os::unix::fs::PermissionsExt;

    let project = TestProject::new();
    project.write("top.syl", CLEAN);
    let module = project.write("sv/Top.sv", "previous module");
    let list = project.write("sv/filelist.f", "previous list");
    let dir = project.0.join("sv");
    let original = fs::metadata(&dir).unwrap().permissions();
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o555)).unwrap();
    let result = project.run(".", &["emit", "top.syl", "--out-dir", "sv"]);
    fs::set_permissions(dir, original).unwrap();
    success(&result);
    assert!(fs::read_to_string(module).unwrap().contains("module Top"));
    assert_eq!(fs::read_to_string(list).unwrap().trim(), "Top.sv");
}

#[cfg(unix)]
#[test]
fn failed_first_write_preserves_an_existing_output_and_removes_a_new_one() {
    let project = TestProject::new();
    project.write("top.syl", CLEAN);
    let old = project.write("old.sv", "previous module");
    for path in ["old.sv", "new.sv"] {
        // Limit generated file writes in this child only. Ignoring SIGXFSZ
        // makes the filesystem return a normal error to the CLI.
        let result = Command::new("sh")
            .current_dir(&project.0)
            .args(["-c", r#"trap '' XFSZ && ulimit -f 0 && exec "$@""#, "emit"])
            .arg(env!("CARGO_BIN_EXE_sylc"))
            .args([
                "emit",
                "--no-std",
                "--diagnostics-format=json",
                "top.syl",
                "--out",
                path,
            ])
            .output()
            .unwrap();
        failure(&result);
        let diagnostic = &report(&result)["diagnostics"][0];
        assert_eq!(diagnostic["code"], "E_IO", "{diagnostic}");
        assert!(
            diagnostic["message"].as_str().unwrap().contains(path),
            "{diagnostic}"
        );
        assert_eq!(fs::read_to_string(&old).unwrap(), "previous module");
        assert!(!project.0.join("new.sv").exists());
    }
}
