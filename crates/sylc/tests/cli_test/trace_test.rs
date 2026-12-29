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
        (
            wave.replace("#2", "#3"),
            vec!["--signal", "Chip.data"],
            "end at different",
        ),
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

fn exceeded(output: &Output, hint: &str) {
    failure(output);
    let diagnostic = &report(output)["diagnostics"][0];
    assert_eq!(diagnostic["code"], "E_TRACE_LIMIT", "{diagnostic}");
    let message = diagnostic["message"].as_str().unwrap();
    assert!(
        message.contains("--max-value-bytes") && message.contains(hint),
        "{message}"
    );
}

#[test]
fn compact_wide_vectors_are_limited_before_expanding_selected_values() {
    let p = TestProject::new();
    let mut data = "$var wire 1 ! clk $end\n".to_string();
    for i in 0..4096 {
        data.push_str(&format!("$var wire 1048576 n{i} data{i} $end\n"));
    }
    data.push_str("$enddefinitions $end\n#0 0!\n");
    for i in 0..4096 {
        data.push_str(&format!("bx n{i}\n"));
    }
    p.write("wave.vcd", &data);
    exceeded(&inspect(&p, &[]), "--signal");
    let selected = inspect(&p, &["--signal", "clk", "--max-value-bytes", "1"]);
    success(&selected);
    assert_eq!(trace(&selected)["signals"][0]["value"], "0");
}

#[test]
fn change_limits_include_short_rows_and_aliases_but_skip_unrequested_history() {
    let p = TestProject::new();
    p.write("wave.vcd", WAVE);
    let args = [
        "--signal",
        "TOP.Pipe.data",
        "--changes",
        "--max-value-bytes",
        "48",
    ];
    let mut early = args.to_vec();
    early.extend(["--at", "0"]);
    success(&inspect(&p, &early));
    exceeded(&inspect(&p, &args), "--at");
    let mut aliases = args.to_vec();
    aliases.extend(["--signal", "TOP.Pipe.stage.q", "--at", "0"]);
    exceeded(&inspect(&p, &aliases), "--at");
    aliases[4] = "128";
    let output = inspect(&p, &aliases);
    success(&output);
    let data = trace(&output);
    assert_eq!(data["signals"][0]["changes"], data["signals"][1]["changes"]);
    let mut changes = String::from("$var wire 1 ! q $end\n$enddefinitions $end\n");
    for i in 0..512 {
        changes.push_str(&format!("#{i} {}!\n", i % 2));
    }
    p.write("wave.vcd", &changes);
    let small = ["--signal", "q", "--changes", "--max-value-bytes", "1024"];
    exceeded(&inspect(&p, &small), "--at");
    success(&inspect(&p, &["--signal", "q", "--max-value-bytes", "1"]));
}

#[test]
fn comparison_budget_charges_the_bounded_window_once_and_checks_mismatch_context() {
    let p = TestProject::new();
    let mut wave = String::from("$var wire 4 ! q $end\n$enddefinitions $end\n");
    for i in 0..5000 {
        wave.push_str(&format!("#{i} b{:b} !\n", i % 16));
    }
    p.write("wave.vcd", &wave);
    p.write("other.vcd", &wave);
    // Two 4-bit values and one retained 16-byte packed value per file.
    let args = ["--context", "0", "--max-value-bytes", "40"];
    let output = compare(&p, &args);
    success(&output);
    assert_eq!(trace(&output)["comparison"]["samples"], "5000");
    exceeded(&compare(&p, &["--max-value-bytes", "40"]), "--context");
    p.write("other.vcd", &wave.replacen("b0 !", "bz !", 1));
    exceeded(&compare(&p, &args), "--context");
    let output = compare(&p, &["--context", "0", "--max-value-bytes", "56"]);
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(trace(&output)["mismatch"]["right"], "zzzz");
}

#[test]
fn an_early_fault_survives_shorter_recordings_while_equal_prefixes_cannot_pass() {
    let p = TestProject::new();
    let first = waveform(
        "1ns",
        "#0 0! b0 % #1 1! b1 % #2 0! #3 1! b10 % #4 0! #5 1! b11 % #6 0!",
    );
    let short = waveform("1ns", "#0 0! b0 % #1 1! b1 % #2 0! #3 1! b10 %");
    let fault = short.replace("#3 1! b10 %", "#3 1! bz %");
    let by_edge = ["--clock", "Chip.clk", "--signal", "Chip.data"];
    let by_time = ["--signal", "Chip.data"];
    for (mode, samples, time) in [
        (by_edge.as_slice(), "2", "2"),
        (by_time.as_slice(), "4", "3"),
    ] {
        for reversed in [false, true] {
            p.write("wave.vcd", if reversed { &fault } else { &first });
            p.write("other.vcd", if reversed { &first } else { &fault });
            let output = compare(&p, mode);
            assert_eq!(output.status.code(), Some(1), "{output:?}");
            let data = trace(&output);
            let comparison = &data["comparison"];
            assert_eq!(comparison["equal"], false);
            assert_eq!(comparison["samples"], samples);
            let coverage = &comparison["coverage"];
            assert_eq!(coverage["complete"], false);
            assert!(coverage["warning"].as_str().unwrap().contains("compared"));
            if mode == by_edge {
                assert_eq!(coverage["left_edges"], if reversed { "2" } else { "3" });
                assert_eq!(coverage["right_edges"], if reversed { "3" } else { "2" });
            } else {
                assert!(coverage["left_edges"].is_null() && coverage["right_edges"].is_null());
            }
            assert_eq!(data["mismatch"]["time"], time);
            assert_eq!(
                data["mismatch"]["left"],
                if reversed { "zzzz" } else { "0010" }
            );
            let diag = &report(&output)["diagnostics"][0];
            assert_eq!(diag["code"], "E_TRACE_MISMATCH");
            assert!(
                diag["message"]
                    .as_str()
                    .unwrap()
                    .contains("incomplete coverage")
            );
        }
        p.write("wave.vcd", &first);
        p.write("other.vcd", &short);
        let output = compare(&p, mode);
        failure(&output);
        let diag = &report(&output)["diagnostics"][0];
        assert_eq!(diag["code"], "E_TRACE");
        assert!(diag["message"].as_str().unwrap().contains("compared"));
        p.write("other.vcd", &first);
        let output = compare(&p, mode);
        success(&output);
        assert_eq!(trace(&output)["comparison"]["coverage"]["complete"], true);
        // Even the unpaired tail must be validated before emitting a mismatch.
        p.write("wave.vcd", &format!("{first}#7 0! #8 b1q %"));
        p.write("other.vcd", &fault);
        let output = compare(&p, mode);
        failure(&output);
        assert!(
            report(&output)["diagnostics"][0]["message"]
                .as_str()
                .unwrap()
                .contains("VCD line")
        );
    }
}
