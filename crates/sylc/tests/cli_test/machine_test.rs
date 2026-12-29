use super::*;

fn result(output: &Output, status: &str, exit_code: i32) -> Value {
    assert_eq!(output.status.code(), Some(exit_code), "{output:?}");
    let doc = report(output);
    assert_eq!(doc["schema_version"], 1);
    assert_eq!(doc["status"], status);
    assert_eq!(doc["exit_code"], exit_code);
    assert_eq!(doc.get("usage").is_some(), exit_code == 2);
    doc
}

#[test]
fn machine_contract_covers_every_advertised_command_before_dispatch() {
    let project = TestProject::new();
    project.write("syl.toml", "[");
    let data = inventory(&project);
    let machine = &data["machine"];
    assert_eq!(machine["stream"], "stderr");
    assert_eq!(machine["documents"], 1);
    assert_eq!(machine["args"], json!(["--machine"]));
    assert_eq!(machine["status_exit_codes"], data["exit_codes"]);
    assert_eq!(machine["stdout"]["usage_error"], "empty");
    assert_eq!(
        named(&data["global_arguments"], "--machine")["max_values"],
        0
    );
    let schema: Value = serde_json::from_slice(
        &fs::read(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../..")
                .join(machine["schema_path"].as_str().unwrap()),
        )
        .unwrap(),
    )
    .unwrap();
    assert_eq!(schema["required"], machine["fields"]);
    assert_eq!(
        schema["$defs"]["usage"]["required"],
        machine["usage_fields"]
    );
    let flag = machine["args"][0].as_str().unwrap();
    for command in data["commands"].as_array().unwrap() {
        let name = command["name"].as_str().unwrap();
        let bad = project.run("", &[name, "--unknown-option", flag]);
        assert!(bad.stdout.is_empty(), "{name}");
        let doc = result(&bad, "usage_error", 2);
        assert_eq!(doc["usage"]["kind"], "unknown_argument", "{name}");
        assert_eq!(doc["usage"]["arguments"], json!(["--unknown-option"]));
        assert_fields(&doc["usage"], &machine["usage_fields"]);
        let diagnostics = doc["diagnostics"].as_array().unwrap();
        assert_eq!(diagnostics.len(), 1);
        assert_eq!(diagnostics[0]["code"], machine["usage_error_code"]);
        assert_eq!(diagnostics[0]["source"], "sylc");
        assert_eq!(diagnostics[0]["severity"], "error");
        assert!(diagnostics[0]["location"].is_null());
        assert_fields(&diagnostics[0], &data["diagnostics"]["diagnostic_fields"]);
    }
}

#[test]
fn parser_details_and_post_parse_validation_have_distinct_results() {
    let p = TestProject::new();
    let parse_error = |args: &[&str], kind: &str| {
        let output = p.run("", &[&["--machine"], args].concat());
        assert!(output.stdout.is_empty());
        let doc = result(&output, "usage_error", 2);
        assert_eq!(doc["usage"]["kind"], kind);
        assert_eq!(doc["diagnostics"][0]["code"], "E_USAGE");
        doc["usage"].clone()
    };
    let missing = parse_error(&["explain"], "missing_argument");
    assert_eq!(missing["arguments"], json!(["<CODE>"]));
    let invalid = parse_error(&["--diagnostics-format", "yaml", "check"], "invalid_value");
    assert_eq!(invalid["values"], json!(["yaml"]));
    assert_eq!(invalid["valid_values"], json!(["human", "json"]));
    let conflict = parse_error(
        &["emit", "--out", "a", "--out-dir", "b"],
        "argument_conflict",
    );
    assert!(
        conflict["conflicts_with"][0]
            .as_str()
            .unwrap()
            .starts_with("--out-dir")
    );
    parse_error(&["--no-std=yes"], "value_count");
    parse_error(&["help", "unknown"], "invalid_subcommand");
    parse_error(&["--machine", "check"], "argument_conflict");

    for format in ["--diagnostics-format=human", "--diagnostics-format=json"] {
        let output = p.run(
            "",
            &[format, "--out", "a", "emit", "--machine", "--out", "b"],
        );
        failure(&output);
        let doc = result(&output, "failure", 1);
        assert_eq!(doc["diagnostics"][0]["code"], "E_CLI");
    }
    for name in ["a", "b"] {
        assert!(!p.0.join(name).exists());
    }
}

#[cfg(unix)]
#[test]
fn invalid_utf8_in_an_option_is_an_encoded_usage_error() {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
    let out = Command::new(env!("CARGO_BIN_EXE_sylc"))
        .args(["--machine", "test", "--filter"])
        .arg(OsStr::from_bytes(b"\xff"))
        .output()
        .unwrap();
    assert_eq!(
        result(&out, "usage_error", 2)["usage"]["kind"],
        "invalid_utf8"
    );
    assert!(out.stdout.is_empty());
}

#[cfg(target_os = "linux")]
#[test]
fn failed_help_output_is_reported_and_unwritable_stderr_cannot_succeed() {
    let full = || {
        fs::OpenOptions::new()
            .write(true)
            .open("/dev/full")
            .unwrap()
    };
    let version = || {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_sylc"));
        cmd.args(["--machine", "--version"]);
        cmd
    };
    let out = version().stdout(full()).output().unwrap();
    assert_eq!(result(&out, "failure", 1)["diagnostics"][0]["code"], "E_IO");
    let out = version().stderr(full()).output().unwrap();
    assert_eq!(out.status.code(), Some(1));

    let project = TestProject::new();
    project.write("top.syl", CLEAN);
    let out = Command::new(env!("CARGO_BIN_EXE_sylc"))
        .current_dir(&project.0)
        .args(["--machine", "test", "--json", "top.syl"])
        .stdout(full())
        .output()
        .unwrap();
    let doc = result(&out, "failure", 1);
    assert_eq!(doc["diagnostics"][0]["code"], "E_IO");
    assert!(doc.get("test_status").is_none());
}

#[test]
fn file_names_and_option_values_never_select_machine_mode() {
    let p = TestProject::new();
    for args in [
        &["check", "--unknown", "--", "--machine"][..],
        &["--manifest=--machine", "--unknown"],
        &["sim", "--top=--machine", "--unknown"],
        &["emit", "--out=--machine", "--unknown"],
        &["--machine=false", "check"],
    ] {
        let out = p.run("", args);
        assert_eq!(out.status.code(), Some(2), "{args:?}");
        assert!(out.stdout.is_empty());
        assert!(out.stderr.starts_with(b"error: "), "{args:?}");
    }
    p.write("top.syl", CLEAN);
    let emitted = p.run("", &["emit", "top.syl", "--out=--machine"]);
    success(&emitted);
    assert!(emitted.stderr.is_empty());
    assert!(
        fs::read_to_string(p.0.join("--machine"))
            .unwrap()
            .contains("module Top")
    );
}

#[test]
fn help_version_and_success_keep_command_stdout() {
    let p = TestProject::new();
    p.write("top.syl", CLEAN);
    for args in [
        &["--help"][..],
        &["help", "check"],
        &["sim", "--help"],
        &["--version"],
        &["capabilities", "--json"],
        &["check", "top.syl"],
        &["top.syl"],
    ] {
        let original = p.run("", args);
        success(&original);
        let out = p.run("", &[&["--machine"], args].concat());
        let doc = result(&out, "success", 0);
        assert_eq!(out.stdout, original.stdout, "{args:?}");
        assert_eq!(doc["diagnostics"], json!([]));
    }
}

#[test]
fn machine_mode_preserves_all_v1_diagnostics_and_unicode_coordinates() {
    let p = TestProject::new();
    let check = |source: &str| {
        p.write("top.syl", source);
        let legacy = p.run("", &["check", "--diagnostics-format=json", "top.syl"]);
        let out = p.run("", &["check", "--machine", "top.syl"]);
        failure(&out);
        let doc = result(&out, "failure", 1);
        assert_eq!(doc["diagnostics"], report(&legacy)["diagnostics"]);
        doc
    };
    assert!(check(DUPLICATE)["diagnostics"][0]["related"][0]["location"].is_object());
    let doc = check("cell Top() { 雪😀 }\r\n");
    assert_eq!(doc["diagnostics"].as_array().unwrap().len(), 2);
    let emoji = &doc["diagnostics"][1]["location"];
    assert_eq!(emoji["byte_start"], 16);
    assert_eq!(emoji["byte_end"], 20);
    assert_eq!(emoji["start_column"], 15);
    assert_eq!(emoji["end_column"], 16);
}

#[test]
fn warning_only_is_a_success_with_its_source_location() {
    let p = TestProject::new();
    let example = p.run("", &["explain", "W_SIM_UNIQUE", "--json"]);
    let guide: Value = serde_json::from_slice(&example.stdout).unwrap();
    p.write("top.syl", guide["example"]["before"].as_str().unwrap());
    let out = p.run("", &["--machine", "sim", "--top", "Top", "top.syl"]);
    let doc = result(&out, "success", 0);
    assert_eq!(doc["diagnostics"][0]["severity"], "warning");
    assert_eq!(doc["diagnostics"][0]["code"], "W_SIM_UNIQUE");
    assert_eq!(doc["diagnostics"][0]["location"]["file"], "top.syl");
}
