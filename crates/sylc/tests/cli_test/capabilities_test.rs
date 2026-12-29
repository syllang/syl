use super::*;
use std::collections::BTreeSet;

fn named<'a>(entries: &'a Value, name: &str) -> &'a Value {
    entries
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["name"] == name)
        .unwrap_or_else(|| panic!("missing {name} in {entries}"))
}

fn inventory(project: &TestProject) -> Value {
    let output = project.run("", &["capabilities", "--json"]);
    success(&output);
    assert!(output.stderr.is_empty());
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn deterministic_inventory_bypasses_projects_and_rejects_emit_arguments() {
    let project = TestProject::new();
    let original = project.run("", &["capabilities", "--json"]);
    success(&original);
    project.write("syl.toml", "[");
    let output = project.run(
        "",
        &[
            "--diagnostics-format=json",
            "capabilities",
            "--json",
            "--manifest",
            "missing.toml",
        ],
    );
    success(&output);
    assert_eq!(
        report(&output),
        json!({"schema_version": 1, "diagnostics": []})
    );
    assert_eq!(output.stdout, original.stdout);
    let data = inventory(&project);
    assert_eq!(data["schema_version"], 1);
    assert_eq!(data["name"], "sylc");
    assert_eq!(data["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(data["default_command"], "emit");

    for prefix in [vec!["--out", "file.sv"], vec!["top.syl"]] {
        let mut args = prefix;
        args.extend(["capabilities", "--json", "--diagnostics-format=json"]);
        let output = project.run("", &args);
        failure(&output);
        assert_eq!(report(&output)["diagnostics"][0]["code"], "E_CLI");
    }
    assert!(!project.0.join("file.sv").exists());
    let help = project.run("", &["capabilities"]);
    success(&help);
    assert!(String::from_utf8(help.stdout).unwrap().contains("Usage:"));
}

#[test]
fn inventory_distinguishes_globals_flags_positional_arity_and_command_defaults() {
    let data = inventory(&TestProject::new());
    assert_eq!(data["argument_rules"]["conflicts_with"], "parser_only");
    assert_eq!(data["argument_rules"]["additional_runtime_checks"], true);
    assert_eq!(data["argument_rules"]["environment_probed"], false);
    let globals = &data["global_arguments"];
    assert_eq!(
        named(globals, "--diagnostics-format")["values"],
        json!(["human", "json"])
    );
    assert_eq!(named(globals, "--std-root")["repeatable"], true);
    assert_eq!(named(globals, "--resource")["repeatable"], true);
    let rules = &data["argument_rules"];
    let choices = &rules["resource_commands"];
    assert_eq!(choices["with_instance"], rules["instance_commands"]);
    let direct = choices["without_instance"].as_array().unwrap();
    for command in [
        "build", "check", "instance", "replay", "sim", "synth", "test", "trace",
    ] {
        assert!(direct.contains(&json!(command)));
    }
    assert!(!direct.contains(&json!("emit")));
    assert_eq!(choices["requires_without_instance"]["test"], "--plan");
    assert_eq!(
        choices["requires_any_without_instance"]["trace"],
        json!(["--top", "--case"])
    );
    assert_eq!(choices["requires_without_instance"]["check"], "--top");
    assert_eq!(choices["requires_without_instance"]["replay"], "--case");
    assert_eq!(named(globals, "--no-std")["max_values"], 0);
    assert_eq!(named(&data["arguments"], "--version")["short"], "-V");

    let args = |name| &named(&data["commands"], name)["arguments"];
    let files = named(args("check"), "FILE_OR_DIR");
    assert_eq!(files["position"], 1);
    assert_eq!(files["required"], false);
    assert_eq!(files["value_type"], "path");
    assert_eq!(files.get("max_values"), Some(&Value::Null));
    assert_eq!(named(args("init"), "PATH")["defaults"], json!(["."]));
    assert_eq!(named(args("new"), "PATH")["required"], true);
    assert_eq!(named(&data["commands"], "check")["outputs"], json!([]));
    let format = &named(&data["commands"], "fmt")["outputs"][0];
    assert_eq!(format["in_place"], true);
    assert_eq!(format["when_absent"], json!(["--check"]));
    for name in ["init", "new"] {
        let scaffold = &named(&data["commands"], name)["outputs"][0];
        assert_eq!(scaffold["path_arg"], "PATH");
        assert_eq!(scaffold["format"], "project");
    }
    for command in ["sim", "prove", "cover"] {
        assert_eq!(named(args(command), "--top")["required"], false);
        assert_eq!(
            named(&data["commands"], command)["argument_groups"],
            json!([{"arguments":["--top", "--instance"], "required": true, "multiple": false}])
        );
    }
    let replay = named(&data["commands"], "replay");
    assert_eq!(named(args("replay"), "--top")["required"], false);
    assert_eq!(
        replay["argument_groups"],
        json!([{
            "arguments": ["--case", "--witness"], "required": true, "multiple": false
        }])
    );
    assert_eq!(
        replay["required_unless_any"],
        json!({"--top":["--instance","--case"]})
    );
    assert_eq!(replay["requires"], json!({"--compare-source":"--case"}));
    assert_eq!(
        named(&data["commands"], "sim")["required_unless_any"],
        json!({"INPUT":["--manifest", "--instance"]})
    );
    assert_eq!(named(args("sim"), "--param")["value_names"], json!(["K=V"]));
    assert_eq!(named(args("sim"), "--param")["repeatable"], true);
    let memory = named(args("sim"), "--mem-init");
    assert_eq!(memory["repeatable"], true);
    assert_eq!(memory["value_names"], json!(["MEMORY=FILE"]));
    assert_eq!(
        named(args("sim"), "--cycles")["value_type"],
        "unsigned_integer"
    );
    assert_eq!(named(args("sim"), "--cycles")["defaults"], json!(["1"]));
    assert_eq!(named(args("test"), "--cycles")["defaults"], json!(["16"]));
    assert_eq!(
        named(args("sim"), "--cpu-mode")["values"],
        json!(["auto", "batch", "family"])
    );
    assert_eq!(
        named(args("emit"), "--out-dir")["conflicts_with"],
        json!(["--out"])
    );
    assert_eq!(
        named(args("emit"), "--out")["conflicts_with"],
        json!(["--out-dir"])
    );
    assert_eq!(
        named(args("sim"), "--stimulus")["conflicts_with"],
        json!(["--cycles", "--interactive"])
    );
}

fn assert_fields(document: &Value, fields: &Value) {
    let actual: BTreeSet<_> = document
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    let documented: BTreeSet<_> = fields
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert_eq!(actual, documented);
}

#[test]
fn documented_streams_and_fields_match_actual_reports() {
    let project = TestProject::new();
    let data = inventory(&project);
    let json_stdout = |name| {
        named(&data["commands"], name)["outputs"]
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| entry["stream"] == "stdout" && entry["format"] == "json")
            .unwrap()
    };
    assert_fields(&data, &json_stdout("capabilities")["fields"]);
    assert_eq!(
        data["schema_version"],
        json_stdout("capabilities")["schema_version"]
    );

    let guide = project.run("", &["explain", "E_SYNTAX_PARSE", "--json"]);
    success(&guide);
    let guide: Value = serde_json::from_slice(&guide.stdout).unwrap();
    assert_fields(&guide, &json_stdout("explain")["fields"]);
    assert_fields(&guide["example"], &json_stdout("explain")["example_fields"]);
    assert_eq!(
        guide["schema_version"],
        json_stdout("explain")["schema_version"]
    );

    let diagnostics = &data["diagnostics"];
    assert_eq!(diagnostics["stream"], "stderr");
    let args: Vec<_> = diagnostics["args"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    project.write("top.syl", DUPLICATE);
    let output = project.run("", &[args.as_slice(), &["check", "top.syl"]].concat());
    failure(&output);
    let errors = report(&output);
    assert_fields(&errors, &diagnostics["fields"]);
    assert_eq!(diagnostics["schema_version"], errors["schema_version"]);
    let diagnostic = &errors["diagnostics"][0];
    assert_fields(diagnostic, &diagnostics["diagnostic_fields"]);
    assert_fields(&diagnostic["location"], &diagnostics["location"]["fields"]);
    assert_fields(&diagnostic["related"][0], &diagnostics["related_fields"]);

    project.write("top.syl", "cell TestOk(clk: in Clock) {}\n");
    let output = project.run(
        "",
        &["test", "--json", "top.syl", "--diagnostics-format=json"],
    );
    success(&output);
    let tests: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_fields(&tests, &json_stdout("test")["fields"]);
    assert_fields(&tests["tests"][0], &json_stdout("test")["case_fields"]);
    assert_eq!(
        tests["tests"][0]["status"],
        json_stdout("test")["statuses"][0]
    );
    assert_eq!(
        json_stdout("test").get("schema_version"),
        Some(&Value::Null)
    );
    assert_eq!(tests["passed"], 1);
    assert_eq!(report(&output)["diagnostics"], json!([]));

    project.write("top.syl", "cell TestInput(clk: in Clock, x: in Bit) {}\n");
    let failed = project.run(
        "",
        &["test", "--json", "top.syl", "--diagnostics-format=json"],
    );
    assert_eq!(failed.status.code(), Some(1));
    let tests: Value = serde_json::from_slice(&failed.stdout).unwrap();
    assert_fields(&tests["tests"][0], &json_stdout("test")["case_fields"]);
    assert_eq!(
        tests["tests"][0]["status"],
        json_stdout("test")["statuses"][1]
    );
    assert_eq!(report(&failed)["diagnostics"][0]["code"], "E_TEST");

    let usage = project.run(
        "",
        &["check", "--diagnostics-format=json", "--no-such-flag"],
    );
    assert_eq!(usage.status.code(), Some(2));
    assert!(serde_json::from_slice::<Value>(&usage.stderr).is_err());
    assert_eq!(diagnostics["usage_error_format"], "text");
}

#[path = "capabilities_contracts_test.rs"]
mod contracts;

#[path = "machine_test.rs"]
mod machine;
