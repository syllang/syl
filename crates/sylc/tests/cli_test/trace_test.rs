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

fn waveform(scale: &str, body: &str) -> String {
    format!(
        r#"$timescale {scale} $end
$scope module Chip $end
$var wire 1 ! clk $end
$var wire 4 % z_alias [3:0] $end
$var wire 4 % data [3:0] $end
$upscope $end
$enddefinitions $end
{body}
"#
    )
}

fn compare(project: &TestProject, extra: &[&str]) -> Output {
    let mut args = vec!["--compare", "other.vcd"];
    args.extend_from_slice(extra);
    inspect(project, &args)
}

#[test]
fn absolute_comparison_aligns_timescales_and_carries_forward_sparse_changes() {
    let project = TestProject::new();
    project.write(
        "wave.vcd",
        &waveform("1ns", "#0 0! bx % #1 1! #4 0! bz1 % #7"),
    );
    let other = waveform(
        "10 ps",
        "#0 0! bXxXx % #50 #100 1! #250 #400 0! bZZZ1 % #700",
    );
    project.write("other.vcd", &other);
    let output = compare(&project, &[]);
    success(&output);
    let data = trace(&output);
    assert_eq!(data["comparison"]["alignment"], "fs");
    assert_eq!(data["comparison"]["samples"], "6");
    assert_eq!(data["comparison"]["equal"], true);
    assert!(data["mismatch"].is_null());
    assert_eq!(data["at"], "7");
    assert_eq!(data["comparison"]["at"], "700");

    project.write("other.vcd", &other.replace("#250", "#250 bz %"));
    let output = compare(&project, &[]);
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(
        report(&output)["diagnostics"][0]["code"],
        "E_TRACE_MISMATCH"
    );
    let data = trace(&output);
    assert_eq!(data["comparison"]["equal"], false);
    let mismatch = &data["mismatch"];
    // Only the right recording has a timestamp here. The first alias is
    // chosen by path, regardless of declaration order. X is distinct from Z.
    assert_eq!(mismatch["path"], "Chip.data");
    assert_eq!(mismatch["time"], "2500000");
    assert_eq!(mismatch["left_tick"], "1");
    assert_eq!(mismatch["right_tick"], "250");
    assert_eq!(mismatch["left"], "xxxx");
    assert_eq!(mismatch["right"], "zzzz");
    let context = mismatch["context"].as_array().unwrap();
    assert_eq!(context.len(), 5);
    assert_eq!(context[0]["time"], "500000");
    assert_eq!(context[4]["left"], "zzz1");
    assert_eq!(data["signals"][1]["value"], "xxxx");
    assert_eq!(data["signals"][1]["compared"]["value"], "zzzz");
}

#[test]
fn rising_and_falling_comparison_samples_settled_edges_by_ordinal() {
    let project = TestProject::new();
    let first = waveform(
        "1ns",
        "#0 0! bx % #1 1! b1 % #2 0! b11 % #3 1! b10 % #4 0! b0 %",
    );
    let second = waveform(
        "1ps",
        "#11 0! b0 % #14 1! b0 % #14 b1 % #21 0! b10 % #24 1! #28 0! b0 %",
    );
    project.write("wave.vcd", &first);
    project.write("other.vcd", &second);
    let args = ["--clock", "Chip.clk", "--signal", "Chip.data"];
    let output = compare(&project, &args);
    success(&output);
    let data = trace(&output);
    assert_eq!(data["comparison"]["alignment"], "rising_edge");
    assert_eq!(data["comparison"]["samples"], "2");
    assert_eq!(data["comparison"]["at"], "24");
    assert_eq!(data["at"], "3");
    assert_eq!(data["signals"].as_array().unwrap().len(), 1);
    // Last rising edge, even though the data was cleared at the falling edge.
    assert_eq!(data["signals"][0]["value"], "0010");
    let output = compare(
        &project,
        &[
            "--clock",
            "Chip.clk",
            "--signal",
            "Chip.data",
            "--edge",
            "falling",
            "--context",
            "0",
        ],
    );
    assert_eq!(output.status.code(), Some(1));
    let data = trace(&output);
    let mismatch = &data["mismatch"];
    assert_eq!(mismatch["time"], "1");
    assert_eq!(mismatch["left_tick"], "2");
    assert_eq!(mismatch["right_tick"], "21");
    assert_eq!(mismatch["left"], "0011");
    assert_eq!(mismatch["right"], "0010");
    assert_eq!(mismatch["context"].as_array().unwrap().len(), 1);
}

#[test]
fn incomparable_or_incomplete_dumps_never_pass_as_equal() {
    let project = TestProject::new();
    let wave = waveform("1ns", "#0 0! b0 % #1 1! #2 0!");
    project.write("wave.vcd", &wave);
    let clock = vec!["--clock", "Chip.clk"];
    for (other, args, reason) in [
        (wave.replace("#0", "#1"), vec![], "start at different"),
        (wave.replace("#2", "#3"), vec![], "end at different"),
        (
            wave.replace("$timescale 1ns $end", ""),
            vec![],
            "lacks $timescale",
        ),
        (wave.replace("data", "other"), vec![], "lacks Chip.data"),
        (
            wave.replace("4 %", "3 %").replace("[3:0]", "[2:0]"),
            vec![],
            "different widths",
        ),
        (
            wave.replace("[3:0]", "[0:3]"),
            vec![],
            "different packed ranges",
        ),
        (wave.replace("b0 %", ""), vec![], "no recorded value"),
        (
            wave.replace("1!", "0!"),
            clock.clone(),
            "unequal clock edge counts",
        ),
        (wave.replace("1!", "z!"), clock.clone(), "clock is z"),
        (wave.clone(), vec!["--clock", "Chip.z_alias"], "not one bit"),
        (
            wave.clone(),
            vec!["--clock", "Chip.unknown"],
            "clock Chip.unknown not found",
        ),
        (
            format!("{}#3 invalid", wave.replace("b0 %", "b1 %")),
            vec![],
            "VCD line",
        ),
    ] {
        project.write("other.vcd", &other);
        let output = compare(&project, &args);
        failure(&output);
        let diag = &report(&output)["diagnostics"][0];
        assert_eq!(diag["code"], "E_TRACE");
        assert!(diag["message"].as_str().unwrap().contains(reason), "{diag}");
    }
    let none = wave.replace("1!", "0!");
    project.write("wave.vcd", &none);
    project.write("other.vcd", &none);
    let output = compare(&project, &clock);
    failure(&output);
    assert!(
        report(&output)["diagnostics"][0]["message"]
            .as_str()
            .unwrap()
            .contains("no comparable")
    );
}

#[test]
fn tick_override_and_explicit_scopes_keep_different_testbenches_comparable() {
    let project = TestProject::new();
    let body = "#0 0! bz % #10 1! b0 % #15 0!";
    project.write("wave.vcd", &waveform("1ns", body));
    project.write(
        "other.vcd",
        &waveform("1ps", body).replace("Chip", "Harness"),
    );
    let output = compare(
        &project,
        &[
            "--scope",
            "Chip",
            "--compare-scope",
            "Harness",
            "--by-tick",
            "--signal",
            "data",
        ],
    );
    success(&output);
    let data = trace(&output);
    assert_eq!(data["comparison"]["alignment"], "tick");
    assert_eq!(data["signals"][0]["path"], "data");
    assert_eq!(data["signals"][0]["compared"]["vcd_path"], "Harness.data");
}
