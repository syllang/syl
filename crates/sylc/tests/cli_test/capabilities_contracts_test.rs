//! Select reports as an external consumer would, then verify actual documents.
use super::*;

#[path = "verification_capabilities_test.rs"]
mod verification;

const JSON: &str = "--diagnostics-format=json";
const TOP: &str = "cell Top(clk: in Clock, d: in Bit, y: out Bit) { y := d assert(d) }\n";

fn read(path: &Path) -> Value {
    serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
}

fn output<'a>(inventory: &'a Value, name: &str, stream: &str, selectors: &[&str]) -> &'a Value {
    let matches = named(&inventory["commands"], name)["outputs"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|o| {
            let flags = |key| {
                o[key]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|v| v.as_str().unwrap())
            };
            o["format"] == "json"
                && o["stream"] == stream
                && flags("when_present").all(|f| f == "--json" || selectors.contains(&f))
                && flags("when_absent").all(|f| !selectors.contains(&f))
                && o.get("filename")
                    .is_none_or(|f| selectors.contains(&f.as_str().unwrap()))
        })
        .collect::<Vec<_>>();
    assert_eq!(matches.len(), 1, "{name} {stream} {selectors:?}");
    matches[0]
}

fn verify(contract: &Value, document: &Value) {
    let mut fields = contract["fields"].clone();
    for key in contract["optional_fields"].as_array().into_iter().flatten() {
        if document.get(key.as_str().unwrap()).is_some() {
            fields.as_array_mut().unwrap().push(key.clone());
        }
    }
    assert_fields(document, &fields);
    assert_eq!(document["schema_version"], contract["schema_version"]);
    if let Some(kind) = contract.get("kind") {
        assert_eq!(&document["kind"], kind);
    }
    if let Some(path) = contract["schema_path"].as_str() {
        let schema = read(
            &Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../..")
                .join(path),
        );
        assert_eq!(schema["required"], fields);
    }
}

fn checked(project: &TestProject, data: &Value, args: &[&str]) -> Value {
    let result = project.run("", &[args, &["--json", JSON]].concat());
    success(&result);
    assert_eq!(report(&result)["diagnostics"], json!([]));
    let document = serde_json::from_slice(&result.stdout).unwrap();
    verify(output(data, args[0], "stdout", args), &document);
    document
}

#[test]
fn commands_and_options_are_available_in_the_installed_cli() {
    let p = TestProject::new();
    let data = inventory(&p);
    let help = p.run("", &["--help"]);
    success(&help);
    let help = String::from_utf8(help.stdout).unwrap();
    for cmd in data["commands"].as_array().unwrap() {
        let name = cmd["name"].as_str().unwrap();
        assert!(
            help.lines()
                .any(|l| l.split_whitespace().next() == Some(name))
        );
        let out = p.run("", &[name, "--help"]);
        success(&out);
        let text = String::from_utf8(out.stdout).unwrap();
        for a in cmd["arguments"]
            .as_array()
            .unwrap()
            .iter()
            .chain(data["global_arguments"].as_array().unwrap())
        {
            let flag = a["name"].as_str().unwrap();
            if flag.starts_with("--") {
                assert!(text.split_whitespace().any(|v| v == flag), "{name} {flag}");
            }
        }
    }
}

#[test]
fn instance_stdout_and_file_follow_the_same_contract() {
    let project = TestProject::new();
    project.write("top.syl", TOP);
    let data = inventory(&project);
    let args = ["instance", "--top", "Top", "top.syl"];
    let document = checked(&project, &data, &args);
    let to_file = project.run("", &[&args[..], &["--out", "selection.json"]].concat());
    success(&to_file);
    assert!(to_file.stdout.is_empty());
    let file = read(&project.0.join("selection.json"));
    verify(output(&data, "instance", "file", &["--out"]), &file);
    assert_eq!(file, document);
    assert_eq!(file["mode"], "concrete");
    assert_eq!(file["tool_version"], env!("CARGO_PKG_VERSION"));
}

#[test]
fn native_test_verdicts_distinguish_no_matches_from_failures_and_passes() {
    let p = TestProject::new();
    let data = inventory(&p);
    let machine = &data["machine"];
    let contract = output(&data, "test", "stdout", &["--machine"]);
    let legacy = output(&data, "test", "stdout", &[]);
    assert!(legacy["schema_version"].is_null());
    let cases = "cell TestOk(clk: in Clock) {}\ncell TestBad(clk: in Clock, x: in Bit) {}\n";
    for (source, filter, status, passed, failed, exit) in [
        (CLEAN, "", "NO_TESTS", 0, 0, 1),
        (cases, "absent", "NO_TESTS", 0, 0, 1),
        (cases, "Ok", "PASS", 1, 0, 0),
        (cases, "Bad", "FAIL", 0, 1, 1),
        (cases, "", "FAIL", 1, 1, 1),
    ] {
        p.write("top.syl", source);
        let mut args = vec!["test", "top.syl"];
        if !filter.is_empty() {
            args.extend(["--filter", filter]);
        }
        let text = p.run("", &[&["--machine"], args.as_slice()].concat());
        assert_eq!(text.status.code(), Some(exit));
        assert_eq!(report(&text)["test_status"], status);
        if status == "NO_TESTS" {
            assert_eq!(text.stdout, b"0 passed, 0 failed\n");
        }
        args.push("--json");
        let old = p.run("", &[args.as_slice(), &[JSON]].concat());
        assert_eq!(old.status.code(), Some(exit));
        let original: Value = serde_json::from_slice(&old.stdout).unwrap();
        verify(legacy, &original);
        assert!(original.get("status").is_none());
        assert!(original.get("schema_version").is_none());
        args.push("--machine");
        let out = p.run("", &args);
        assert_eq!(out.status.code(), Some(exit));
        let summary: Value = serde_json::from_slice(&out.stdout).unwrap();
        verify(contract, &summary);
        assert_eq!(summary["status"], status);
        assert_eq!(summary["passed"], passed);
        assert_eq!(summary["failed"], failed);
        let tests = summary["tests"].as_array().unwrap();
        assert_eq!(tests.len(), passed + failed);
        for case in tests {
            assert_fields(case, &contract["case_fields"]);
        }
        let result = report(&out);
        assert_eq!(
            result["status"],
            if exit == 0 { "success" } else { "failure" }
        );
        assert_eq!(result["exit_code"], exit);
        assert_eq!(result["test_status"], status);
        assert_eq!(machine["test_status_exit_codes"][status], exit);
        assert_eq!(result["diagnostics"], report(&old)["diagnostics"]);
        if exit == 0 {
            assert_eq!(result["diagnostics"], json!([]));
        } else {
            assert_eq!(result["diagnostics"][0]["code"], "E_TEST");
            assert_eq!(contract["failure_diagnostics_by_status"][status], "E_TEST");
        }
    }
}

#[test]
fn aborted_runs_and_test_plans_never_claim_a_native_verdict() {
    let p = TestProject::new();
    let data = inventory(&p);
    p.write("top.syl", TOP);
    p.write("bad.syl", DUPLICATE);
    for args in [
        &["bad.syl"][..],
        &["top.syl", "--cycles", "18446744073709551615"],
        &["top.syl", "--plan", "missing.json"],
    ] {
        let out = p.run("", &[&["--machine", "test", "--json"], args].concat());
        failure(&out);
        assert!(report(&out).get("test_status").is_none());
    }
    let contract = output(&data, "test", "stdout", &["--machine", "--plan"]);
    for (expected, status, exit) in [(1, "PASS", 0), (0, "FAIL", 1)] {
        let plan = json!({"schema_version":1, "top":"Top", "clocks":{"clk":{"period":1}},
                          "steps":[{"drive":{"d":1}, "expect":{"y":expected}}]});
        p.write("plan.json", &plan.to_string());
        let args = ["test", "top.syl", "--plan", "plan.json", "--json"];
        let before = p.run("", &args);
        let out = p.run("", &[&["--machine"][..], &args].concat());
        assert_eq!(out.status.code(), Some(exit));
        assert_eq!(out.stdout, before.stdout);
        let summary: Value = serde_json::from_slice(&out.stdout).unwrap();
        verify(contract, &summary);
        assert_eq!(summary["status"], status);
        let result = report(&out);
        assert!(result.get("test_status").is_none());
        assert_eq!(result["exit_code"], exit);
    }
}

#[test]
fn a_failing_plan_emits_a_versioned_verdict_a_replay_and_a_debuggable_trace() {
    let p = TestProject::new();
    let data = inventory(&p);
    p.write("top.syl", TOP);
    let plan = json!({"schema_version":1, "top":"Top", "clocks":{"clk":{"period":1}},
                      "steps":[{"drive":{"d":1}, "expect":{"y":0}}]});
    p.write("plan.json", &plan.to_string());
    let args = [
        "test",
        "top.syl",
        "--plan",
        "plan.json",
        "--replay",
        "steps.json",
        "--failure-vcd",
        "failure.vcd",
        "--json",
        JSON,
    ];
    let result = p.run("", &args);
    assert_eq!(result.status.code(), Some(1));
    let doc: Value =
        serde_json::from_slice(&result.stdout).unwrap_or_else(|_| panic!("{result:?}"));
    let contract = output(&data, "test", "stdout", &args);
    verify(contract, &doc);
    assert_fields(&doc["failure"], &contract["failure_fields"]);
    assert_fields(&doc["replay"], &contract["replay_fields"]);
    assert_eq!(doc["replay"]["kind"], "mismatch");
    assert_eq!(doc["failure"]["code"], "E_TEST_EXPECT");
    assert_eq!(
        report(&result)["diagnostics"][0]["code"],
        doc["failure"]["code"]
    );
    let array = read(&p.0.join("steps.json"));
    let replay = output(&data, "test", "file", &args);
    assert_eq!(replay["type"], "array");
    assert_eq!(replay["consumer"], json!(["sim", "--stimulus"]));
    assert_eq!(array.as_array().unwrap().len(), 1);
    let sim = p.run(
        "",
        &[
            "sim",
            "top.syl",
            "--top",
            "Top",
            "--stimulus",
            "steps.json",
            JSON,
        ],
    );
    assert_eq!(report(&sim)["diagnostics"][0]["code"], "E_SIM");
    let trace = checked(&p, &data, &["trace", "--vcd", "failure.vcd"]);
    assert!(trace["at"].is_string());
    let inspection = checked(&p, &data, &["inspect", "top.syl", "--top", "Top"]);
    assert!(inspection["signals"].is_array());
}

#[test]
fn formal_job_reports_and_replay_errors_are_distinct_from_usage_errors() {
    let p = TestProject::new();
    let data = inventory(&p);
    p.write("top.syl", TOP);
    for name in ["prove", "cover"] {
        let mut cli = Command::new(env!("CARGO_BIN_EXE_sylc"));
        cli.current_dir(&p.0).env("PATH", &p.0).args([
            name,
            "top.syl",
            "--top",
            "Top",
            "--out-dir",
            name,
            "--json",
            JSON,
        ]);
        if name == "cover" {
            cli.args(["--goal", "y"]);
        }
        let result = cli.output().unwrap();
        assert_eq!(result.status.code(), Some(1));
        let doc: Value =
            serde_json::from_slice(&result.stdout).unwrap_or_else(|_| panic!("{result:?}"));
        let contract = output(&data, name, "stdout", &[]);
        verify(contract, &doc);
        assert_eq!(doc["out_dir"], name);
        assert_eq!(doc["status"], "missing_tool");
        assert_eq!(
            report(&result)["diagnostics"][0]["code"],
            contract["failure_diagnostics_by_status"]["missing_tool"]
        );
        let disk = read(&p.0.join(name).join("result.json"));
        verify(output(&data, name, "file", &["result.json"]), &disk);
        assert!(disk.get("out_dir").is_none());
    }
    let result = p.run(
        "",
        &[
            "replay",
            "top.syl",
            "--top",
            "Top",
            "--witness",
            "absent.json",
            "--stimulus-out",
            "unused.json",
            "--json",
            JSON,
        ],
    );
    assert_eq!(result.status.code(), Some(1));
    let doc: Value = serde_json::from_slice(&result.stdout).unwrap();
    let contract = output(&data, "replay", "stdout", &[]);
    let mut fields = contract["fields"].clone();
    fields
        .as_array_mut()
        .unwrap()
        .extend_from_slice(contract["failure_fields"].as_array().unwrap());
    assert_fields(&doc, &fields);
    assert_eq!(doc["status"], "invalid");
    assert_eq!(
        report(&result)["diagnostics"][0]["code"],
        contract["failure_diagnostics_by_status"]["invalid"]
    );
    assert!(!p.0.join("unused.json").exists());
}

#[test]
fn dependency_actions_and_register_map_modes_have_distinct_write_contracts() {
    let p = TestProject::new();
    let data = inventory(&p);
    let deps = named(&data["commands"], "deps");
    let action = named(&deps["arguments"], "ACTION");
    assert_eq!(action["values"], json!(["check", "fetch", "update"]));
    assert_eq!(action["defaults"], json!(["check"]));
    assert!(
        action["value_help"]["update"]
            .as_str()
            .unwrap()
            .contains("syl.lock")
    );
    p.write(
        "syl.toml",
        "schema_version=1\n[dependencies]\nlogic = { path = 'vendor' }\n",
    );
    p.write(
        "vendor/syl.toml",
        "[project]\nname='logic'\nversion='1.0.0'\n",
    );
    p.write(
        "vendor/wires.syl",
        "cell Buffer(x: in Bit, y: out Bit){ y := x }\n",
    );
    let check = p.run("", &["deps", "--json", "--offline", JSON]);
    failure(&check);
    assert_eq!(
        report(&check)["diagnostics"][0]["code"],
        "E_DEPENDENCY_LOCK"
    );
    assert!(!p.0.join("syl.lock").exists());
    let graph = checked(&p, &data, &["deps", "update", "--offline"]);
    let contract = output(&data, "deps", "stdout", &[]);
    assert_fields(&graph["packages"][0], &contract["package_fields"]);
    let lock = fs::read(p.0.join("syl.lock")).unwrap();
    for action in ["check", "fetch"] {
        assert_eq!(checked(&p, &data, &["deps", action, "--offline"]), graph);
        assert_eq!(fs::read(p.0.join("syl.lock")).unwrap(), lock);
    }
    let csr = named(&data["commands"], "csr");
    assert_eq!(csr["requires"]["--wiring"], "--out-dir");
    assert_eq!(
        csr["argument_groups"],
        json!([{
            "arguments": ["--check", "--out-dir"], "required": true, "multiple": false
        }])
    );
    let help = String::from_utf8(p.run("", &["csr", "--help"]).stdout).unwrap();
    p.write("csr.toml", help.split_once("Example map").unwrap().1);
    for flags in [&[][..], &["--check", "--out-dir", "regs"]] {
        let result = p.run("", &[&["csr", "csr.toml", JSON][..], flags].concat());
        assert_eq!(result.status.code(), Some(2));
    }
    assert!(!p.0.join("regs").exists());
    let result = p.run("", &["csr", "csr.toml", "--out-dir", "regs", JSON]);
    success(&result);
    assert!(result.stdout.is_empty());
    assert_eq!(report(&result)["diagnostics"], json!([]));
    for file in csr["outputs"][0]["files"].as_array().unwrap() {
        let file = file.as_str().unwrap().replace("<name>", "LedCsr");
        assert!(p.0.join("regs").join(file).is_file());
    }
    let wiring = &csr["outputs"][1];
    assert_eq!(wiring["when_present"], json!(["--out-dir", "--wiring"]));
    assert_eq!(wiring["files"], json!(["<name>Wiring.syl"]));
    let file = p.0.join("regs/LedCsrWiring.syl");
    assert!(!file.exists());
    success(&p.run(
        "",
        &["csr", "csr.toml", "--out-dir", "regs", "--wiring", JSON],
    ));
    assert!(file.is_file());
}

#[test]
fn rtl_metadata_is_split_between_the_requested_streams() {
    let p = TestProject::new();
    let data = inventory(&p);
    p.write(
        "top.syl",
        "cell Top(d: in Bit, y: out Bit) { y := not d }\n",
    );
    let common = ["top.syl", "--top", "Top", "--source-map", "map.json"];
    let emit = p.run("", &[&["emit", JSON][..], &common].concat());
    success(&emit);
    assert!(
        String::from_utf8(emit.stdout)
            .unwrap()
            .contains("module Top")
    );
    let map = p.0.join("map.json");
    let combined = read(&map);
    assert_eq!(combined["layout"], "combined");
    verify(output(&data, "emit", "file", &common), &combined);
    let build = checked(&p, &data, &[&["build"][..], &common].concat());
    let split = read(&map);
    assert_eq!(split["layout"], "split");
    verify(output(&data, "build", "file", &common), &split);
    let saved = read(&p.0.join("build/report.json"));
    verify(output(&data, "build", "file", &["report.json"]), &saved);
    assert_eq!(build, saved);
    assert_eq!(checked(&p, &data, &["report"]), build);
    let iface = &output(&data, "build", "stdout", &[])["interface_fields"];
    assert_fields(&build["interface"], iface);
    if synth_test::available("yosys", "-V") {
        let synth = checked(&p, &data, &["synth", "top.syl", "--top", "Top"]);
        let contract = output(&data, "synth", "stdout", &[]);
        assert_fields(&synth["synthesis"], &contract["synthesis_fields"]);
        let delta = checked(&p, &data, &["report", "--compare", "build"]);
        let contract = output(&data, "report", "stdout", &["--compare"]);
        assert_fields(&delta["delta"], &contract["delta_fields"]);
    }
}

#[test]
fn systemverilog_import_writes_its_manifest_to_a_file_only() {
    if !synth_test::available("verilator", "--version") {
        return;
    }
    let p = TestProject::new();
    let data = inventory(&p);
    p.write(
        "vendor.sv",
        "module Vendor(input logic d, output logic y); assign y=d; endmodule\n",
    );
    let args = [
        "import-sv",
        "vendor.sv",
        "--top",
        "Vendor",
        "--out-dir",
        "generated",
        JSON,
    ];
    let out = p.run("", &args);
    success(&out);
    assert!(out.stdout.is_empty());
    assert_eq!(report(&out)["diagnostics"], json!([]));
    let contract = output(&data, "import-sv", "file", &["<cell>.json"]);
    let binding = read(&p.0.join("generated/Syl_Vendor.json"));
    verify(contract, &binding);
    assert_fields(&binding["abi"], &contract["abi_fields"]);
    assert_fields(&binding["adapter"], &contract["artifact_fields"]);
    success(&p.run("", &[&args[..], &["--check"]].concat()));
}

#[test]
fn simulation_model_messages_are_independent_of_cli_output() {
    let p = TestProject::new();
    let data = inventory(&p);
    let sim = named(&data["commands"], "sim");
    let protocol = &sim["model_protocol"];
    p.write("top.syl", TOP);
    p.write("echo.py", include_str!("model_peer_test.py"));
    p.write("steps.json", r#"[{"drive":{"d":1},"clocks":["clk"]}]"#);
    let result = p.run(
        "",
        &[
            "sim",
            "top.syl",
            "--top",
            "Top",
            "--reference-model",
            "echo.py",
            "--stimulus",
            "steps.json",
            JSON,
        ],
    );
    success(&result);
    assert_eq!(report(&result)["diagnostics"], json!([]));
    assert!(String::from_utf8(result.stdout).unwrap().contains("y=1"));
    let log = fs::read_to_string(p.0.join("Top.jsonl")).unwrap();
    let mut operations = BTreeSet::new();
    for (i, line) in log.lines().enumerate() {
        let req: Value = serde_json::from_str(line).unwrap();
        assert_eq!(req["seq"], i);
        assert_eq!(req["version"], protocol["version"]);
        let op = req["op"].as_str().unwrap();
        operations.insert(op.to_string());
        let mut fields = protocol["request_fields"].as_array().unwrap().clone();
        fields.extend_from_slice(protocol["operation_fields"][op].as_array().unwrap());
        if op == "eval" {
            fields.extend_from_slice(protocol["reference_eval_fields"].as_array().unwrap());
            assert_fields(&req["sample"], &protocol["sample_fields"]);
        }
        assert_fields(&req, &Value::Array(fields));
    }
    assert_eq!(
        operations,
        ["init", "eval", "finish"].map(String::from).into()
    );
}

#[test]
fn case_file_contract_matches_a_captured_mismatch() {
    let p = TestProject::new();
    let data = inventory(&p);
    let test = named(&data["commands"], "test");
    assert_eq!(test["requires"]["--case-out"], "--plan");
    assert_eq!(
        test["requires_any"]["--minimize"],
        json!(["--replay", "--case-out"])
    );
    p.write("dut_test.syl", TOP);
    let plan = json!({"schema_version":1, "top":"Top", "clocks":{"clk":{"period":1}},
                      "steps":[{"drive":{"d":1}, "expect":{"y":0}}]});
    p.write("plan_test.json", &plan.to_string());
    let args = [
        "test",
        "dut_test.syl",
        "--plan",
        "plan_test.json",
        "--case-out",
        "case_test.json",
        JSON,
    ];
    let result = p.run("", &args);
    assert_eq!(report(&result)["diagnostics"][0]["code"], "E_TEST_EXPECT");
    let contract = output(&data, "test", "file", &args);
    let case = read(&p.0.join("case_test.json"));
    verify(contract, &case);
    assert_eq!(case["kind"], "mismatch");
    assert_eq!(case["instance"]["mode"], "concrete");
    let replay = checked(
        &p,
        &data,
        &["replay", "dut_test.syl", "--case", "case_test.json"],
    );
    assert_eq!(replay["status"], "reproduced");
    assert_eq!(replay["expected"], case["expected"]);
}
