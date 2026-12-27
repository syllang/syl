use super::*;

const COUNTERS: &str = include_str!("../../../../examples/mvp/counter.syl");

#[test]
fn build_is_relocatable_scoped_and_reportable_without_project_inputs() {
    let project = TestProject::new();
    project.write("syl.toml", "[paths]\nworkspace_roots=['src']\n");
    project.write("src/counters.syl", COUNTERS);
    let result = project.run(
        "",
        &[
            "build",
            "--top",
            "Counter",
            "--diagnostics-format",
            "json",
            "--json",
        ],
    );
    success(&result);
    assert_eq!(report(&result)["diagnostics"], json!([]));
    let root = project.0.join("build");
    let summary: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(summary["schema_version"], 1);
    assert_eq!(summary["top"], "Counter");
    assert_eq!(summary["modules"], json!(["Counter"]));
    assert_eq!(summary["filelist"], json!(["Counter.sv"]));
    assert_eq!(summary["interface"]["ports"][0]["role"]["kind"], "clock");
    assert_eq!(summary["interface"]["ports"][1]["role"]["kind"], "reset");
    assert_eq!(summary["interface"]["ports"][0]["domain"], "D");
    assert_eq!(summary["interface"]["parameters"][0]["name"], "W");
    assert!(summary["interface"]["parameters"][0]["default_expr"].is_null());
    assert_eq!(fs::read(root.join("report.json")).unwrap(), result.stdout);
    assert_eq!(
        fs::read_to_string(root.join("filelist.f")).unwrap(),
        "Counter.sv\n"
    );
    assert!(root.join("Counter.sv").is_file());
    assert!(!root.join("CounterPair.sv").exists());
    let docs = fs::read_to_string(root.join("interface.md")).unwrap();
    assert!(
        docs.contains("synchronous reset, active high") && docs.contains("required"),
        "{docs}"
    );
    project.write("syl.toml", "invalid manifest");
    let reread = project.run("", &["report", "--json"]);
    success(&reread);
    assert_eq!(reread.stdout, result.stdout);
    let human = project.run("", &["report", "build"]);
    success(&human);
    assert!(
        String::from_utf8(human.stdout)
            .unwrap()
            .contains("timing unavailable")
    );
}

#[test]
fn build_validates_the_complete_set_of_destinations_before_writing() {
    for (input, output) in [
        ("syl.toml", "report.json"),
        ("top.syl", "interface.md"),
        ("types.syl", "filelist.f"),
        ("types.syl", "Top.sv"),
        ("build/Top.sv", "report.json"),
    ] {
        let project = TestProject::new();
        project.write("syl.toml", "");
        project.write("types.syl", "bundle Flag { data: Bit }\n");
        project.write(
            "top.syl",
            "use types.Flag\ncell Top(a: in Flag, y: out Bit) { y := a.data }\n",
        );
        let input = project.0.join(input);
        let sentinel = project.write(
            if output == "Top.sv" {
                "build/filelist.f"
            } else {
                "build/Top.sv"
            },
            "existing output",
        );
        let content = fs::read(&input).unwrap();
        fs::hard_link(&input, project.0.join("build").join(output)).unwrap();
        let result = project.run("", &["build", "--top", "Top", "top.syl"]);
        failure(&result);
        assert!(String::from_utf8_lossy(&result.stderr).contains("E_CLI"));
        assert_eq!(fs::read(input).unwrap(), content);
        assert_eq!(fs::read_to_string(sentinel).unwrap(), "existing output");
        assert_eq!(fs::read_dir(project.0.join("build")).unwrap().count(), 2);
    }
}

#[test]
fn bad_tops_and_emission_flags_fail_before_publishing() {
    let project = TestProject::new();
    project.write("top.syl", CLEAN);
    for args in [
        &["build", "--top", "Missing", "top.syl"][..],
        &["build", "--top", "Top; write_json elsewhere", "top.syl"],
        &["--out", "elsewhere", "build", "--top", "Top", "top.syl"],
        &["--out-dir", "elsewhere", "report"],
    ] {
        failure(&project.run("", args));
    }
    assert!(!project.0.join("build").exists());
    assert!(!project.0.join("elsewhere").exists());
}

#[test]
fn report_rejects_bad_schema_inconsistent_design_and_control_characters() {
    let project = TestProject::new();
    project.write("top.syl", CLEAN);
    let result = project.run("", &["build", "--top", "Top", "--json", "top.syl"]);
    success(&result);
    let summary: Value = serde_json::from_slice(&result.stdout).unwrap();
    for (field, value) in [
        ("schema_version", json!(2)),
        ("top", json!("Other")),
        ("top", json!("Top\u{001b}[0m")),
        ("modules", json!(["Top", "Top"])),
        ("filelist", json!(["../other.sv"])),
        ("other", json!(true)),
    ] {
        let mut invalid = summary.clone();
        invalid[field] = value;
        project.write("bad.json", &invalid.to_string());
        let result = project.run("", &["report", "bad.json", "--diagnostics-format", "json"]);
        failure(&result);
        assert_eq!(report(&result)["diagnostics"][0]["code"], "E_REPORT");
    }
}

#[test]
fn filelist_orders_dependencies_and_is_stable_across_output_directories() {
    let project = TestProject::new();
    project.write("top.syl", COUNTERS);
    let build = |dir| {
        project.run(
            "",
            &[
                "build",
                "--top",
                "CounterPair",
                "--out-dir",
                dir,
                "top.syl",
                "--json",
            ],
        )
    };
    let first = build("one");
    success(&first);
    let second = build("another build");
    success(&second);
    assert_eq!(first.stdout, second.stdout);
    assert_eq!(
        fs::read_to_string(project.0.join("one/filelist.f")).unwrap(),
        "Counter.sv\nCounterPair.sv\n"
    );
    for file in [
        "Counter.sv",
        "CounterPair.sv",
        "filelist.f",
        "interface.md",
        "report.json",
    ] {
        assert_eq!(
            fs::read(project.0.join("one").join(file)).unwrap(),
            fs::read(project.0.join("another build").join(file)).unwrap(),
        );
    }
}
