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
