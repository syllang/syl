use super::*;

#[test]
fn every_advertised_example_reproduces_its_code_and_verifies_its_correction() {
    let inventory = TestProject::new().run("", &["capabilities", "--json"]);
    success(&inventory);
    let inventory: Value = serde_json::from_slice(&inventory.stdout).unwrap();
    let codes: Vec<_> = inventory["diagnostics"]["explainable_codes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|code| code.as_str().unwrap())
        .collect();
    assert!(codes.windows(2).all(|pair| pair[0] < pair[1]));
    for code in [
        "E_USAGE",
        "E_SYNTAX_PARSE",
        "E_MANIFEST_PARSE",
        "E_MIDDLE_TYPE_MISMATCH",
        "E_MIDDLE_MISSING_ARGUMENT",
        "E_MIDDLE_MISSING_INPUT",
        "E_MIDDLE_INVALID_DISCONNECT",
        "E_MIDDLE_COMBINATIONAL_CYCLE",
        "E_MIDDLE_INVALID_MATCH",
        "E_MIDDLE_LITERAL_OUT_OF_RANGE",
        "E_MIDDLE_NEXT_TARGET_NOT_REG",
        "E_MIDDLE_DUPLICATE_HARDWARE_DRIVER",
        "E_MIDDLE_CDC_VIOLATION",
        "E_MIDDLE_DYNAMIC_INOUT_CONNECTION",
        "E_MIDDLE_HIDDEN_INOUT_ENABLE",
        "E_MIDDLE_INOUT_DECODE_LIMIT",
        "E_MIDDLE_CONST_WORD_LIMIT",
        "E_MIDDLE_UNKNOWN_AGGREGATE_FIELD",
        "E_MIDDLE_DUPLICATE_VIEW",
        "E_MIDDLE_FSM_MISSING_TRANSITION",
        "E_MIDDLE_PIPELINE_FLOW_MISMATCH",
        "E_MIDDLE_COMPILE_ERROR",
        "E_TEST_SCOREBOARD",
        "E_TEST_TIMEOUT",
        "E_REPLAY_INPUT",
        "E_TRACE_MISMATCH",
        "E_DEPENDENCY_LOCK",
        "E_DEPENDENCY_FETCH",
        "E_CSR_ALIGNMENT",
        "E_CSR_OVERLAP",
        "E_TEST_COVERAGE",
        "E_RESOURCE",
        "E_SIM",
        "E_TEST",
        "W_SIM_UNIQUE",
    ] {
        assert!(codes.contains(&code));
    }
    for code in codes {
        verify_example(code);
    }
}

fn verify_example(code: &str) {
    let project = TestProject::new();
    let guide = project.run(
        "",
        &["explain", code, "--json", "--diagnostics-format=json"],
    );
    success(&guide);
    assert_eq!(report(&guide)["diagnostics"], json!([]));
    let guide: Value = serde_json::from_slice(&guide.stdout).unwrap();
    assert_eq!(guide["schema_version"], 1);
    assert_eq!(guide["code"], code);
    assert!(!guide["summary"].as_str().unwrap().is_empty());
    assert!(!guide["suggestion"].as_str().unwrap().is_empty());

    let example = &guide["example"];
    for support in example
        .get("supporting_file")
        .into_iter()
        .chain(example["additional_files"].as_array().into_iter().flatten())
    {
        project.write(
            support["file"].as_str().unwrap(),
            support["contents"].as_str().unwrap(),
        );
    }
    let args: Vec<_> = example["args"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    let run = |source: &str, args: &[&str]| {
        if args.contains(&"deps") {
            assert!(args.contains(&"--offline"));
        }
        project.write(example["file"].as_str().unwrap(), source);
        Command::new(env!("CARGO_BIN_EXE_sylc"))
            .current_dir(&project.0)
            .env_remove("SYL_STD_ROOT")
            .arg("--diagnostics-format=json")
            .args(args)
            .output()
            .unwrap()
    };
    let before = run(example["before"].as_str().unwrap(), &args);
    let status = match example["severity"].as_str().unwrap() {
        "error" if code == "E_USAGE" => 2,
        "error" => 1,
        "warning" => 0,
        severity => panic!("unexpected severity {severity}"),
    };
    assert_eq!(before.status.code(), Some(status), "{code} {example}");
    let diagnostics = report(&before);
    let issues = diagnostics["diagnostics"].as_array().unwrap();
    assert_eq!(issues.len(), 1, "{code} {diagnostics}");
    assert_eq!(issues[0]["code"], code, "{diagnostics}");
    assert_eq!(issues[0]["severity"], example["severity"], "{diagnostics}");
    if matches!(
        code,
        "E_MIDDLE_MISSING_ARGUMENT" | "E_MIDDLE_INVALID_DISCONNECT"
    ) {
        assert_eq!(issues[0]["location"]["start_line"], 2, "{diagnostics}");
        assert_eq!(
            issues[0]["related"][0]["location"]["start_line"], 1,
            "{diagnostics}"
        );
    }
    if code == "E_MIDDLE_HIDDEN_INOUT_ENABLE" {
        assert_eq!(issues[0]["location"]["start_line"], 3, "{diagnostics}");
        assert_eq!(
            issues[0]["related"][0]["location"]["start_line"], 2,
            "{diagnostics}"
        );
    }
    let after_args = example["after_args"]
        .as_array()
        .map(|argv| argv.iter().map(|v| v.as_str().unwrap()).collect::<Vec<_>>());
    let after = run(
        example["after"].as_str().unwrap(),
        after_args.as_deref().unwrap_or(&args),
    );
    success(&after);
    assert_eq!(report(&after)["diagnostics"], json!([]), "{code}");
    check_verdict(code, &project, &args, &before, &after);
}

fn check_verdict(
    code: &str,
    project: &TestProject,
    args: &[&str],
    before: &Output,
    after: &Output,
) {
    if code == "E_RESOURCE" {
        assert!(before.stdout.is_empty());
        assert!(String::from_utf8_lossy(&after.stdout).contains("q=01011010"));
    }
    if code == "E_USAGE" {
        assert!(before.stdout.is_empty());
        assert_eq!(report(before)["usage"]["kind"], "invalid_value");
        assert_eq!(report(after)["status"], "success");
        let result: Value = serde_json::from_slice(&after.stdout).unwrap();
        assert_eq!(result["passed"], 1);
        assert_eq!(result["failed"], 0);
        assert_eq!(result["tests"][0]["cycles"], 2);
    }
    if args.contains(&"emit") {
        assert!(before.stdout.is_empty());
        assert!(String::from_utf8_lossy(&after.stdout).contains("module Top"));
    }
    if args.contains(&"deps") {
        let check = project.run("", &["deps", "check", "--offline", "--json"]);
        success(&check);
        assert_eq!(check.stdout, after.stdout);
    }
    if args.contains(&"replay") {
        let replayed: Value = serde_json::from_slice(&after.stdout).unwrap();
        assert_eq!(replayed["status"], "reproduced");
        assert_eq!(replayed["failure"]["cycle"], 1);
    }
    if code == "E_TRACE_MISMATCH" {
        let different: Value = serde_json::from_slice(&before.stdout).unwrap();
        let equal: Value = serde_json::from_slice(&after.stdout).unwrap();
        assert_eq!(different["mismatch"]["path"], "Top.y");
        assert_eq!(equal["comparison"]["equal"], true);
    }
    if args.contains(&"--plan") {
        if code == "E_TEST_PLAN" {
            assert!(before.stdout.is_empty());
        } else {
            let failed: Value = serde_json::from_slice(&before.stdout).unwrap();
            assert_eq!(failed["status"], "FAIL");
            assert_eq!(failed["failure"]["code"], code);
        }
        let fixed: Value = serde_json::from_slice(&after.stdout).unwrap();
        assert_eq!(fixed["status"], "PASS");
        assert!(fixed["failure"].is_null());
    }
}

#[test]
fn explanations_work_outside_a_valid_project_and_never_accept_legacy_emit_options() {
    let project = TestProject::new();
    project.write("syl.toml", "[");
    let code = "E_MIDDLE_DUPLICATE_HARDWARE_DRIVER";
    let human = project.run("", &["explain", code]);
    success(&human);
    assert!(human.stderr.is_empty());
    let human = String::from_utf8(human.stdout).unwrap();
    let first = project.run("", &["explain", code, "--json"]);
    let second = project.run(
        "",
        &["--manifest", "absent.toml", "explain", "--json", code],
    );
    success(&first);
    success(&second);
    assert_eq!(first.stdout, second.stdout);
    let guide: Value = serde_json::from_slice(&first.stdout).unwrap();
    for expected in [
        code,
        guide["summary"].as_str().unwrap(),
        guide["suggestion"].as_str().unwrap(),
        guide["example"]["before"].as_str().unwrap(),
        guide["example"]["after"].as_str().unwrap(),
        "sylc check",
    ] {
        assert!(human.contains(expected), "{human}");
    }

    let conflict = project.run(
        "",
        &[
            "--out",
            "out.sv",
            "explain",
            code,
            "--json",
            "--diagnostics-format=json",
        ],
    );
    failure(&conflict);
    assert_eq!(report(&conflict)["diagnostics"][0]["code"], "E_CLI");
    assert!(!project.0.join("out.sv").exists());
}

#[test]
fn missing_explanations_return_a_structured_error_without_guessing() {
    let project = TestProject::new();
    for code in [
        "E_MIDDLE_UNKNOWN_TO_THIS_COMPILER",
        "e_syntax_parse",
        "E_SYNTAX_PARSE\nhello",
    ] {
        let output = project.run(
            "",
            &["explain", code, "--json", "--diagnostics-format=json"],
        );
        failure(&output);
        let report = report(&output);
        let errors = report["diagnostics"].as_array().unwrap();
        assert_eq!(errors.len(), 1);
        let error = &errors[0];
        assert_eq!(error["code"], "E_EXPLAIN");
        assert_eq!(error["source"], "sylc");
        assert!(error["location"].is_null());
        assert!(
            error["message"]
                .as_str()
                .unwrap()
                .contains("capabilities --json")
        );
        assert!(!error["message"].as_str().unwrap().contains('\n'));
    }
}
