use super::*;

#[test]
fn project_workflows_stop_at_the_stage_they_require() {
    let project = TestProject::new();
    project.write("syl.toml", "[");
    success(&project.run(".", &["new", "demo"]));

    // Formatting uses the manifest's roots, without attempting to decode
    // hardware summaries or run a semantic analysis.
    let source = project.write("src/top.syl", "cell   Top( ) { }");
    let other = project.write("outside.syl", "cell   Outside( ) { }");
    project.write(
        "syl.toml",
        "[paths]\nworkspace_roots = ['src']\nopaque_summaries = ['absent.json']\n",
    );
    success(&project.run(".", &["fmt"]));
    assert_ne!(fs::read_to_string(source).unwrap(), "cell   Top( ) { }");
    success(&project.run(".", &["fmt", "--check"]));
    assert_eq!(fs::read_to_string(other).unwrap(), "cell   Outside( ) { }");
    let check = project.run(".", &["check", "--diagnostics-format=json"]);
    failure(&check);
    assert_eq!(report(&check)["diagnostics"][0]["code"], "E_PROJECT");

    // An explicitly empty workspace must not fall back to formatting cwd.
    project.write("syl.toml", "[paths]\nworkspace_roots = []\n");
    let fmt = project.run(".", &["fmt", "--diagnostics-format=json"]);
    failure(&fmt);
    assert_eq!(report(&fmt)["diagnostics"][0]["code"], "E_CLI");
}

#[test]
fn every_analyzed_command_reports_the_same_source_errors_before_writing() {
    let project = TestProject::new();
    let sv = project.write("previous.sv", "keep");
    let vcd = project.write("previous.vcd", "keep");
    for source in ["cell Top(a: in Bit {", DUPLICATE] {
        project.write("top.syl", source);
        let run = |args: &[&str]| {
            let mut options = vec!["--diagnostics-format=json"];
            options.extend_from_slice(args);
            let result = project.run(".", &options);
            failure(&result);
            report(&result)
        };
        let check = run(&["check", "top.syl"]);
        assert_eq!(check["schema_version"], 1);
        assert_eq!(check["diagnostics"][0]["location"]["file"], "top.syl");
        for command in [
            &["--out", "previous.sv", "top.syl"][..],
            &["emit", "top.syl", "--out-dir", "generated"],
            &["sim", "top.syl", "--top", "Top", "--vcd", "previous.vcd"],
            &["test", "top.syl", "--json"],
            &[
                "test",
                "top.syl",
                "--plan",
                "missing.json",
                "--replay",
                "previous.sv",
            ],
        ] {
            assert_eq!(run(command), check, "{command:?}");
        }
    }
    assert_eq!(fs::read_to_string(sv).unwrap(), "keep");
    assert_eq!(fs::read_to_string(vcd).unwrap(), "keep");
    assert!(!project.0.join("generated").exists());
}

#[test]
fn successful_commands_retain_source_locations_for_runtime_warnings() {
    let project = TestProject::new();
    project.write(
        "unique.syl",
        "cell Top(i:in Bit)->y:Bit {\n y:= select unique { i=>1,i=>0, default=>0,}\n}\n",
    );
    project.write("steps.json", r#"[{"drive":{"i":1}}]"#);
    let result = project.run(
        ".",
        &[
            "sim",
            "unique.syl",
            "--top",
            "Top",
            "--stimulus",
            "steps.json",
            "--diagnostics-format=json",
        ],
    );
    success(&result);
    let report = report(&result);
    let warning = report["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["code"] == "W_SIM_UNIQUE")
        .unwrap();
    assert_eq!(warning["severity"], "warning");
    assert_eq!(warning["location"]["file"], "unique.syl");
    assert_eq!(warning["location"]["start_line"], 2);
}
