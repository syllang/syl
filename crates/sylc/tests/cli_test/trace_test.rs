use super::*;

const WAVE: &str = r#"
$timescale 1ns $end
$scope module TOP $end
$scope module Pipe $end
$var wire 4 ! data [3:0] $end
$var wire 1 # clk $end
$var wire 1 % missing $end
$scope module stage $end
$var reg 4 ! q [3:0] $end
$upscope $end
$upscope $end
$upscope $end
$enddefinitions $end
#0 bX ! 0#
#2 b1 ! #2 b10 !
#3 b10 ! 1#
#5 bZ ! 0#
#9007199254740993
"#;

fn inspect(project: &TestProject, extra: &[&str]) -> Output {
    let mut args = vec![
        "trace",
        "--vcd",
        "wave.vcd",
        "--json",
        "--diagnostics-format",
        "json",
    ];
    args.extend_from_slice(extra);
    project.run("", &args)
}

fn trace(output: &Output) -> Value {
    serde_json::from_slice(&output.stdout).expect("stdout must contain one JSON trace report")
}

#[test]
fn raw_selection_uses_exact_paths_aliases_and_lossless_ticks() {
    let project = TestProject::new();
    project.write("wave.vcd", WAVE);
    project.write("syl.toml", "deliberately invalid");
    let output = inspect(&project, &["--scope", "TOP"]);
    success(&output);
    assert_eq!(report(&output)["diagnostics"], json!([]));
    let data = trace(&output);
    assert_eq!(data["kind"], "syl.trace");
    assert_eq!(data["schema_version"], 1);
    assert_eq!(data["vcd"]["timescale_fs"], "1000000");
    assert_eq!(data["vcd"]["end"], "9007199254740993");
    assert_eq!(data["at"], "9007199254740993");
    let signals = data["signals"].as_array().unwrap();
    assert_eq!(signals.len(), 4);
    assert_eq!(signals[0]["path"], "Pipe.clk");
    assert_eq!(signals[1]["value"], "zzzz");
    assert_eq!(signals[1]["code"], signals[3]["code"]);
    assert!(signals[2]["value"].is_null());
    assert_eq!(signals[3]["path"], "Pipe.stage.q");
    assert_eq!(signals[3]["vcd_path"], "TOP.Pipe.stage.q");
    assert_eq!(signals[3]["range"], json!([3, 0]));
    assert_eq!(signals[3]["width"], 4);
    assert!(signals[3].get("changes").is_none());
    assert_eq!(output.stdout, inspect(&project, &["--scope", "TOP"]).stdout);
}

#[test]
fn at_and_changes_query_the_final_value_at_each_timestamp() {
    let project = TestProject::new();
    project.write("wave.vcd", WAVE);
    let output = inspect(
        &project,
        &[
            "--scope",
            "TOP.Pipe",
            "--signal",
            "stage.q",
            "--at",
            "4",
            "--changes",
        ],
    );
    success(&output);
    let data = trace(&output);
    assert_eq!(data["at"], "4");
    assert_eq!(data["signals"].as_array().unwrap().len(), 1);
    let signal = &data["signals"][0];
    assert_eq!(signal["value"], "0010");
    assert_eq!(
        signal["changes"],
        json!([
            {"time":"0","value":"xxxx"}, {"time":"2","value":"0010"}
        ])
    );
    let output = project.run(
        "",
        &[
            "trace",
            "--vcd",
            "wave.vcd",
            "--signal",
            "TOP.Pipe.stage.q",
            "--changes",
        ],
    );
    success(&output);
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(text.contains("TOP.Pipe.stage.q = zzzz"));
    assert!(text.contains("#2 0010"));
}

#[test]
fn reports_missing_paths_bad_timestamps_and_corrupt_unselected_data() {
    let project = TestProject::new();
    for (body, args, message) in [
        (WAVE.to_string(), vec!["--scope", "Pipeline"], "no signals"),
        (WAVE.to_string(), vec!["--signal", "data"], "not found"),
        (
            WAVE.to_string(),
            vec!["--at", "9007199254740994"],
            "outside",
        ),
        (
            format!("{WAVE}b1q !"),
            vec!["--at", "0", "--signal", "TOP.Pipe.clk"],
            "VCD line",
        ),
        (
            "$var wire 1 ! a $end $enddefinitions $end".to_string(),
            vec![],
            "no VCD timestamps",
        ),
    ] {
        project.write("wave.vcd", &body);
        let output = inspect(&project, &args);
        failure(&output);
        let diag = &report(&output)["diagnostics"][0];
        assert_eq!(diag["code"], "E_TRACE");
        assert!(
            diag["message"].as_str().unwrap().contains(message),
            "{diag}"
        );
    }
}

#[test]
fn raw_queries_reject_unused_project_options() {
    let project = TestProject::new();
    project.write("wave.vcd", WAVE);
    let output = inspect(&project, &["--manifest", "unrelated.toml"]);
    failure(&output);
    assert_eq!(report(&output)["diagnostics"][0]["code"], "E_CLI");
}
