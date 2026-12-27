use super::*;

const COUNTER: &str = include_str!("../../../../examples/mvp/counter.syl");

fn simulate(project: &TestProject) {
    project.write("syl.toml", "[paths]\nworkspace_roots = ['src']\n");
    project.write("src/counter.syl", COUNTER);
    success(&project.run(
        "",
        &[
            "sim",
            "src/counter.syl",
            "--top",
            "CounterPair",
            "--cycles",
            "3",
            "--param",
            "W=4",
            "--vcd",
            "wave.vcd",
        ],
    ));
}

fn linked(project: &TestProject, args: &[&str]) -> Output {
    let mut command = vec![
        "trace",
        "--vcd",
        "wave.vcd",
        "--json",
        "--diagnostics-format",
        "json",
        "--top",
        "CounterPair",
        "--param",
        "W=4",
    ];
    command.extend_from_slice(args);
    project.run("", &command)
}

fn trace(output: &Output) -> Value {
    serde_json::from_slice(&output.stdout).expect("stdout must contain one JSON trace report")
}

#[test]
fn verified_source_links_share_origins_but_preserve_instance_paths() {
    let p = TestProject::new();
    simulate(&p);
    let args = [
        "--signal",
        "CounterPair.right.count",
        "--signal",
        "CounterPair.left.count",
        "--changes",
    ];
    let output = linked(&p, &args);
    success(&output);
    assert_eq!(output.stdout, linked(&p, &args).stdout);
    let data = trace(&output);
    assert_eq!(data["top"], "CounterPair");
    let provenance = &data["vcd"]["provenance"];
    assert_eq!(provenance["status"], "verified");
    assert_eq!(provenance["schema_version"], 1);
    assert_eq!(provenance["sha256"].as_str().unwrap().len(), 64);
    assert_eq!(data["vcd"]["unmapped"], 0);
    let left = &data["signals"][0];
    let right = &data["signals"][1];
    assert_eq!(left["path"], "CounterPair.left.count");
    assert_eq!(right["path"], "CounterPair.right.count");
    assert_ne!(left["code"], right["code"]);
    let source = &left["source"];
    assert_eq!(
        data["sources"],
        json!([{"uri": source["uri"], "sha256": source["sha256"]}])
    );
    assert_eq!(source, &right["source"]);
    assert_eq!(source["sha256"].as_str().unwrap().len(), 64);
    assert!(
        source["uri"]
            .as_str()
            .unwrap()
            .ends_with("/src/counter.syl")
    );
    let start = source["byte_start"].as_u64().unwrap() as usize;
    let end = source["byte_end"].as_u64().unwrap() as usize;
    assert!(COUNTER[start..end].contains("count"));
    let before = &COUNTER[..start];
    assert_eq!(
        source["range"]["start"]["line"],
        before.matches('\n').count()
    );
    assert_eq!(
        source["range"]["start"]["character"],
        before.rsplit('\n').next().unwrap().encode_utf16().count()
    );

    // A moved project has new source URIs and unchanged logical file names.
    let relocated = TestProject::new();
    relocated.write("syl.toml", "[paths]\nworkspace_roots = ['src']\n");
    relocated.write("src/counter.syl", COUNTER);
    fs::copy(p.0.join("wave.vcd"), relocated.0.join("wave.vcd")).unwrap();
    let output = linked(&relocated, &args);
    success(&output);
    let moved = trace(&output);
    assert_eq!(moved["vcd"]["provenance"], *provenance);
    assert_ne!(moved["signals"][0]["source"]["uri"], source["uri"]);
}

#[test]
fn stale_native_sources_specializations_and_schema_are_rejected_before_linking() {
    let p = TestProject::new();
    simulate(&p);
    let wave = fs::read_to_string(p.0.join("wave.vcd")).unwrap();
    assert!(wave.starts_with("$comment syl.trace.source 1 "));
    assert!(!wave.contains(&p.0.display().to_string()));
    let stale = |output: Output| {
        failure(&output);
        assert_eq!(report(&output)["diagnostics"][0]["code"], "E_TRACE_STALE");
    };
    stale(p.run(
        "",
        &[
            "trace",
            "--vcd",
            "wave.vcd",
            "--top",
            "CounterPair",
            "--param",
            "W=5",
            "--diagnostics-format",
            "json",
        ],
    ));
    p.write("src/counter.syl", &format!("// moved\n{COUNTER}"));
    stale(linked(&p, &[]));
    p.write("src/counter.syl", COUNTER);
    p.write(
        "wave.vcd",
        &wave.replace("syl.trace.source 1", "syl.trace.source 2"),
    );
    stale(linked(&p, &[]));
    // Unknown provenance versions remain accessible to a raw VCD reader.
    let output = p.run("", &["trace", "--vcd", "wave.vcd", "--json"]);
    success(&output);
    assert_eq!(trace(&output)["vcd"]["provenance"]["status"], "unverified");
}

#[test]
fn external_waveforms_keep_unverified_status_and_check_selected_widths() {
    for source in [CLEAN, "extern cell Top(y:out Bit)"] {
        check_external_waveform(source);
    }
}

fn check_external_waveform(source: &str) {
    let p = TestProject::new();
    p.write("top.syl", source);
    let wave = "$scope module Top $end $var wire 1 ! y $end $var wire 1 % other $end $upscope $end $enddefinitions $end #0 z! x%";
    p.write("wave.vcd", wave);
    let args = [
        "trace",
        "top.syl",
        "--vcd",
        "wave.vcd",
        "--top",
        "Top",
        "--diagnostics-format",
        "json",
        "--json",
    ];
    let output = p.run("", &args);
    success(&output);
    let data = trace(&output);
    assert_eq!(data["vcd"]["provenance"]["status"], "unverified");
    assert!(data["vcd"]["provenance"]["sha256"].is_null());
    assert_eq!(data["vcd"]["unmapped"], 1);
    assert_eq!(data["signals"].as_array().unwrap().len(), 1);
    assert_eq!(data["signals"][0]["path"], "Top.y");
    assert_eq!(data["signals"][0]["value"], "z");
    assert!(data["signals"][0]["source"].is_object());
    assert!(data["signals"][0]["rtl"].is_null());
    p.write("wave.vcd", &wave.replace("1 ! y", "2 ! y"));
    let output = p.run("", &args);
    failure(&output);
    assert!(
        report(&output)["diagnostics"][0]["message"]
            .as_str()
            .unwrap()
            .contains("2 VCD bits")
    );
    let output = p.run(
        "",
        &[
            "trace",
            "top.syl",
            "--vcd",
            "wave.vcd",
            "--diagnostics-format",
            "json",
        ],
    );
    failure(&output);
    assert_eq!(report(&output)["diagnostics"][0]["code"], "E_CLI");
}

#[test]
fn failed_batch_replay_also_carries_the_design_digest() {
    let p = TestProject::new();
    p.write(
        "fault.syl",
        include_str!("../../../../examples/benchmarks/fault_hunt_pipeline.syl"),
    );
    let output = p.run(
        "",
        &[
            "sim",
            "fault.syl",
            "--top",
            "FaultHuntPipeline",
            "--batch",
            "7",
            "--threads",
            "1",
            "--cycles",
            "12",
            "--seed",
            "2691343690239311708",
            "--backend",
            "cpu-ref",
            "--replay-vcd",
            "wave.vcd",
            "--diagnostics-format",
            "json",
        ],
    );
    failure(&output);
    assert_eq!(report(&output)["diagnostics"][0]["code"], "E_SIM");
    let output = p.run(
        "",
        &[
            "trace",
            "fault.syl",
            "--vcd",
            "wave.vcd",
            "--top",
            "FaultHuntPipeline",
            "--signal",
            "FaultHuntPipeline.guard.trip",
            "--json",
            "--changes",
        ],
    );
    success(&output);
    let data = trace(&output);
    assert_eq!(data["vcd"]["provenance"]["status"], "verified");
    assert!(data["signals"][0]["source"].is_object());
}

#[test]
fn linked_mismatch_reports_the_same_origin_in_json_and_diagnostics() {
    let p = TestProject::new();
    p.write("top.syl", CLEAN);
    let wave = "$scope module Top $end $var wire 1 ! y $end $upscope $end $enddefinitions $end #0 x! #1 z!";
    p.write("wave.vcd", wave);
    p.write("other.vcd", &wave.replace("z!", "1!"));
    let output = p.run(
        "",
        &[
            "trace",
            "top.syl",
            "--top",
            "Top",
            "--vcd",
            "wave.vcd",
            "--compare",
            "other.vcd",
            "--signal",
            "Top.y",
            "--json",
            "--diagnostics-format",
            "json",
        ],
    );
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let data = trace(&output);
    assert_eq!(data["mismatch"]["path"], "Top.y");
    assert_eq!(data["mismatch"]["left"], "z");
    let source = &data["signals"][0]["source"];
    let diagnostic = &report(&output)["diagnostics"][0];
    assert_eq!(diagnostic["code"], "E_TRACE_MISMATCH");
    assert_eq!(diagnostic["location"]["file"], "top.syl");
    for field in ["byte_start", "byte_end"] {
        assert_eq!(diagnostic["location"][field], source[field]);
    }
}

#[test]
fn native_and_canonical_top_spellings_use_the_selected_syl_identity() {
    let p = TestProject::new();
    simulate(&p);
    let qualified = "counter.CounterPair";
    let absolute = "counter.CounterPair.right.count";
    let relative = "CounterPair.right.count";
    let read = |top: &str, signal: &str| {
        let output = p.run(
            "",
            &[
                "trace", "--top", top, "--vcd", "wave.vcd", "--param", "W=4", "--signal", signal,
                "--json",
            ],
        );
        success(&output);
        let data = trace(&output);
        assert_eq!(data["top"], top);
        assert_eq!(data["vcd"]["provenance"]["status"], "verified");
        assert_eq!(data["signals"][0]["path"], signal);
        data
    };
    let first = read(qualified, absolute);
    assert_eq!(first["signals"][0]["vcd_path"], relative);
    success(&p.run(
        "",
        &[
            "sim",
            "src/counter.syl",
            "--top",
            qualified,
            "--param",
            "W=4",
            "--vcd",
            "wave.vcd",
        ],
    ));
    let second = read("CounterPair", relative);
    assert_eq!(second["signals"][0]["vcd_path"], absolute);
    assert_eq!(
        first["signals"][0]["source"],
        second["signals"][0]["source"]
    );
    assert_eq!(first["vcd"]["provenance"], second["vcd"]["provenance"]);
}
