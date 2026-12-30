//! Exercise the public protocol examples directly against the built compiler.
use super::*;
use std::{io::Write, process::Stdio};

const SKID: &str = include_str!("../../../../examples/formal/checked_skid.syl");

fn guide_block(lang: &str, needle: &str) -> &'static str {
    include_str!("../../../../docs/verification-protocol.md")
        .split("```")
        .skip(1)
        .step_by(2)
        .filter_map(|block| block.split_once('\n'))
        .find_map(|(tag, body)| (tag == lang && body.contains(needle)).then_some(body))
        .unwrap_or_else(|| panic!("missing {lang} example containing {needle}"))
}

fn schema(path: &Value) -> Value {
    read(
        &Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .join(path.as_str().unwrap()),
    )
}

fn session_output(p: &TestProject, args: &[&str], input: &str) -> std::process::Output {
    let mut proc = Command::new(env!("CARGO_BIN_EXE_sylc"))
        .current_dir(&p.0)
        .args(["sim", "--interactive", JSON])
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    proc.stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    proc.wait_with_output().unwrap()
}

fn interactive(p: &TestProject, args: &[&str], input: &str) -> Vec<Value> {
    let out = session_output(p, args, input);
    success(&out);
    assert_eq!(report(&out)["diagnostics"], json!([]));
    assert!(out.stdout.ends_with(b"\n"));
    String::from_utf8(out.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

#[test]
fn session_inventory_and_wire_examples_agree() {
    let p = TestProject::new();
    let data = inventory(&p);
    let sim = named(&data["commands"], "sim");
    let spec = &sim["interactive_protocol"];
    assert_eq!(spec["option"], "--interactive");
    assert_eq!(spec["transport"], "stdio");
    assert_eq!(spec["format"], "jsonl");
    assert_eq!(spec["max_in_flight"], 1);
    assert_eq!(spec["max_request_bytes"], 1024 * 1024);
    let outputs: Vec<_> = sim["outputs"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|o| o["stream"] == "stdout")
        .collect();
    assert_eq!(outputs.len(), 2);
    let ordinary = outputs.iter().find(|o| o["format"] == "text").unwrap();
    assert_eq!(ordinary["when_absent"], json!(["--interactive"]));
    let stream = outputs.iter().find(|o| o["format"] == "jsonl").unwrap();
    assert_eq!(stream["when_present"], json!(["--interactive"]));
    assert_eq!(stream["schema_version"], spec["version"]);
    assert_eq!(stream["schema_path"], spec["response_schema_path"]);
    let requests = schema(&spec["request_schema_path"]);
    let responses = schema(&spec["response_schema_path"]);
    let recording = &spec["client_recording"];
    let records = schema(&recording["schema_path"]);
    let header = &records["$defs"]["header"]["properties"];
    for field in ["kind", "schema_version"] {
        assert_eq!(header[field]["const"], recording[field]);
    }
    let example = guide_block("jsonl", "buffered.head");
    let ops: BTreeSet<String> = example
        .lines()
        .chain(guide_block("jsonl", "\"memory\"").lines())
        .map(|line| {
            serde_json::from_str::<Value>(line).unwrap()["op"]
                .as_str()
                .unwrap()
                .to_owned()
        })
        .collect();
    assert_eq!(ops.len(), spec["operations"].as_array().unwrap().len());
    for op in &ops {
        assert!(spec["operations"].as_array().unwrap().contains(&json!(op)));
        assert_eq!(
            requests["$defs"][op.as_str()]["properties"]["op"]["const"],
            *op
        );
        let target = format!("sim-interactive-request-v1.schema.json#/$defs/{op}");
        let recorded = records["$defs"]["exchange"]["oneOf"].as_array().unwrap();
        assert_eq!(
            recorded
                .iter()
                .any(|rule| rule["properties"]["request"]["$ref"] == target),
            op != "close"
        );
    }
    p.write("skid_test.syl", SKID);
    let lines = interactive(&p, &["skid_test.syl", "--top", "CheckedSkid"], example);
    assert_eq!(lines.len(), example.lines().count() + 1);
    let ready = &lines[0];
    assert_eq!(ready["event"], spec["first_event"]);
    assert_eq!(ready["schema_version"], spec["version"]);
    assert_fields(ready, &responses["$defs"]["ready"]["required"]);
    assert_fields(&ready["ports"][0], &responses["$defs"]["port"]["required"]);
    assert_eq!(lines[1]["signals"].as_array().unwrap().len(), 4);
    assert!(lines[1]["next_offset"].is_number());
    assert_eq!(lines[2]["signals"][0]["path"], "CheckedSkid.buffered.head");
    assert_fields(
        &lines[2]["signals"][0],
        &responses["$defs"]["signal"]["required"],
    );
    assert_fields(
        &lines[2]["signals"][0]["source"],
        &responses["$defs"]["source"]["required"],
    );
    assert_eq!(lines[2]["signals"][1]["path"], "CheckedSkid.down.payload");
    assert_eq!(
        lines[5]["values"],
        json!({"buffered.full":"0","buffered.push":"1"})
    );
    assert_eq!(lines[6]["ok"], true);
    let sample: Value = serde_json::from_str(guide_block("json", "\"values\"")).unwrap();
    assert_fields(&sample, &responses["$defs"]["sample"]["required"]);
    assert_eq!(lines[7], sample);
    assert_eq!(lines[8], json!({"ok":true}));
}

#[test]
fn session_shutdown_matches_the_advertised_status_and_stdout_boundary() {
    let p = TestProject::new();
    p.write("dut_test.syl", CLEAN);
    let data = inventory(&p);
    let spec = &named(&data["commands"], "sim")["interactive_protocol"];
    assert_eq!(spec["requires_stdout_eof"], true);
    let codes = &spec["exit_codes"];
    assert_eq!(codes, &json!({"close":0,"clean_eof":0,"terminal":1}));
    for (end, input) in [
        ("clean_eof", ""),
        ("close", "{\"op\":\"close\"}\n"),
        (
            "terminal",
            "{\"op\":\"step\",\"drive\":{\"a\":\"1\"},\"expect\":{\"y\":\"0\"}}\n",
        ),
    ] {
        let out = session_output(&p, &["dut_test.syl", "--top", "Top"], input);
        assert_eq!(json!(out.status.code().unwrap()), codes[end]);
        let mut lines = out.stdout.split(|b| *b == b'\n');
        let ready: Value = serde_json::from_slice(lines.next().unwrap()).unwrap();
        assert_eq!(ready["event"], "ready");
        if end != "clean_eof" {
            let reply: Value = serde_json::from_slice(lines.next().unwrap()).unwrap();
            if end == "close" {
                assert_eq!(reply, json!({"ok":true}));
            } else {
                assert_eq!(reply["terminal"], true);
                assert_eq!(reply["error"]["code"], "mismatch");
            }
        }
        assert_eq!(lines.next(), Some(&b""[..]));
        assert!(lines.next().is_none());
    }
}

#[test]
fn fifo_example_reads_the_whole_memory_without_an_extra_settle() {
    let p = TestProject::new();
    let data = inventory(&p);
    let spec = &named(&data["commands"], "sim")["interactive_protocol"];
    assert_eq!(spec["memory"]["read_only"], true);
    assert_eq!(spec["memory"]["requires_step"], false);
    assert_eq!(spec["peek"]["requires_step"], true);
    assert_eq!(spec["memory"]["address_unit"], "word");
    let req = schema(&spec["request_schema_path"]);
    let res = schema(&spec["response_schema_path"]);
    let memory = &req["$defs"]["memory"];
    assert_eq!(memory["required"], json!(["op", "path", "address"]));
    assert_eq!(memory["properties"]["count"]["default"], 1);
    assert_eq!(memory["properties"]["count"]["maximum"], 256);
    let args = [
        concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples/std/fifo.syl"),
        "--std-root",
        concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples/std"),
        "--top",
        "SyncFifo",
        "--param",
        "T_WIDTH=8",
        "--param",
        "DEPTH=4",
    ];
    let lines = interactive(&p, &args, guide_block("jsonl", "\"memory\""));
    let sample: Value = serde_json::from_str(guide_block("json", "\"words\"")).unwrap();
    assert_fields(&sample, &res["$defs"]["memory"]["required"]);
    assert_eq!(lines.len(), 7);
    assert_eq!(lines[1]["words"], json!(["xxxxxxxx"]));
    assert_eq!(lines[4], sample);
    assert_eq!(
        lines[5]["values"],
        json!({"count":"001","rdata":"00010001"})
    );
    for counter in ["step", "cycle"] {
        assert_eq!(lines[1][counter], 0);
        assert_eq!(lines[3][counter], sample[counter]);
        assert_eq!(lines[5][counter], sample[counter]);
    }
    assert_eq!(lines[6], json!({"ok":true}));
}

#[test]
fn optional_step_messages_match_the_inventory_and_response_schema() {
    let p = TestProject::new();
    let data = inventory(&p);
    let spec = &named(&data["commands"], "sim")["interactive_protocol"];
    let responses = schema(&spec["response_schema_path"]);
    let defs = &responses["$defs"];
    assert_fields(
        &defs["messages"]["properties"],
        &spec["optional_step_fields"],
    );
    p.write(
        "warnings_test.syl",
        r#"cell Top(clk:in Clock,i:in Bit)->y:Bit {
        y:=select unique {i=>1,i=>0,default=>0,}
        log("sample {i:b}")
    }"#,
    );
    let lines = interactive(
        &p,
        &["warnings_test.syl", "--top", "Top"],
        r#"{"op":"step","drive":{"i":"1"},"clocks":["clk"]}
{"op":"peek","read":["y"]}
{"op":"close"}
"#,
    );
    for field in spec["optional_step_fields"].as_array().unwrap() {
        let name = field.as_str().unwrap();
        assert!(lines[1].get(name).is_some());
        assert!(lines[2].get(name).is_none());
    }
    assert_eq!(lines[1]["logs_truncated"], false);
    assert_eq!(lines[1]["warnings_truncated"], false);
    let warning = &lines[1]["warnings"][0];
    assert_fields(warning, &defs["warning"]["required"]);
    assert_fields(&warning["location"], &defs["location"]["required"]);
    assert_eq!(warning["code"], "W_SIM_UNIQUE");
}

#[test]
fn interactive_flag_constraints_hold_before_the_greeting() {
    let p = TestProject::new();
    let data = inventory(&p);
    let sim = named(&data["commands"], "sim");
    let flag = named(&sim["arguments"], "--interactive");
    let base = ["sim", "--top", "Top", "dut_test.syl", "--interactive"];
    p.write("dut_test.syl", CLEAN);
    let conflicts = sim["runtime_constraints"]["conflicts"].as_array().unwrap();
    assert!(conflicts.contains(&json!([["--interactive"], ["--machine"]])));
    for args in [
        [&["--machine"][..], &base].concat(),
        [&base[..], &["--machine"]].concat(),
    ] {
        let out = p.run("", &args);
        failure(&out);
        let envelope = report(&out);
        assert_eq!(envelope["status"], "failure");
        assert_eq!(envelope["exit_code"], 1);
        assert_eq!(envelope["diagnostics"][0]["code"], "E_CLI");
    }
    let incompatible = [
        ("--backend", "auto"),
        ("--batch", "1"),
        ("--cpu-mode", "auto"),
        ("--cycles", "1"),
        ("--extern-model", "Top.ip=model.py"),
        ("--gpu-cache-dir", "cache"),
        ("--gpu-mode", "batch"),
        ("--model-timeout-ms", "1"),
        ("--no-gpu-cache", ""),
        ("--reference-model", "ref.py"),
        ("--replay-vcd", "wave.vcd"),
        ("--seed", "1"),
        ("--stimulus", "in.json"),
        ("--threads", "1"),
        ("--vcd", "out.vcd"),
    ];
    assert_eq!(
        flag["conflicts_with"],
        json!(incompatible.map(|(name, _)| name))
    );
    for (name, value) in incompatible {
        let mut args = base.to_vec();
        args.push(name);
        if !value.is_empty() {
            args.push(value);
        }
        let out = p.run("", &args);
        assert_eq!(out.status.code(), Some(2), "{args:?}: {out:?}");
        assert!(out.stdout.is_empty());
        args.push("--machine");
        let out = p.run("", &args);
        assert_eq!(out.status.code(), Some(2));
        assert!(out.stdout.is_empty());
        let envelope = report(&out);
        assert_eq!(envelope["diagnostics"][0]["code"], "E_USAGE");
        assert_eq!(envelope["usage"]["kind"], "argument_conflict");
        assert_eq!(envelope["usage"]["arguments"], json!(["--interactive"]));
        let conflict = envelope["usage"]["conflicts_with"][0].as_str().unwrap();
        assert_eq!(conflict.split_whitespace().next(), Some(name));
    }
}

#[test]
fn saved_instance_and_direct_sessions_use_the_same_image_before_the_first_step() {
    let p = TestProject::new();
    p.write(
        "rom_test.syl",
        r#"cell Rom(clk:in Clock) -> q: UInt<8> {
        @mem_init_file("fw.hex")
        mem words: [4] UInt<8>
        q := mem_read_comb(words,2)
    }"#,
    );
    p.write("fw.hex", "@2 00\n");
    p.write("loaded_test.hex", "@2 5a\n");
    let load = ["rom_test.syl", "--resource", "fw.hex=loaded_test.hex"];
    success(
        &p.run(
            "",
            &[
                &["instance", "--top", "Rom", "--out", "instance_test.json"][..],
                &load,
            ]
            .concat(),
        ),
    );
    for selection in [["--instance", "instance_test.json"], ["--top", "Rom"]] {
        let records = interactive(
            &p,
            &[&load[..], &selection, &["--fail-on-x"]].concat(),
            r#"{"op":"memory","path":"words","address":2}
{"op":"memory","path":"words","address":4}
{"op":"peek","read":["q"]}
{"op":"step","read":["q"]}
{"op":"close"}
"#,
        );
        assert_eq!(records[1]["words"], json!(["01011010"]));
        for record in &records[1..4] {
            assert_eq!(record["step"], 0);
            assert_eq!(record["cycle"], 0);
        }
        for record in &records[2..4] {
            assert_eq!(record["error"]["code"], "invalid");
            assert_eq!(record["terminal"], false);
        }
        assert_eq!(records[4]["step"], 1);
        assert_eq!(records[4]["values"]["q"], "01011010");
    }
}

#[test]
fn observations_are_optional_and_distinct_from_plan_checks() {
    let p = TestProject::new();
    let data = inventory(&p);
    let command = named(&data["commands"], "test");
    let spec = &command["plan_input"];
    assert_eq!(spec["option"], "--plan");
    let schema = schema(&spec["schema_path"]);
    assert_eq!(
        schema["properties"]["schema_version"]["const"],
        spec["schema_version"]
    );
    assert_eq!(schema["properties"]["observe"]["type"], "object");
    p.write("skid_test.syl", SKID);
    p.write("skid_plan_test.json", guide_block("json", "\"observe\""));
    let args = ["test", "skid_test.syl", "--plan", "skid_plan_test.json"];
    let doc = checked(&p, &data, &args);
    let contract = output(&data, "test", "stdout", &args);
    let first = &doc["observations"]["first"];
    assert_fields(first, &contract["observation_fields"]);
    assert_eq!(
        first,
        &json!({
            "path":"CheckedSkid.buffered.head","width":8,"value":"00010001",
            "tick":2,"cycle":3,"phase":"post"
        })
    );
    assert!(
        contract["observation_phases"]
            .as_array()
            .unwrap()
            .contains(&first["phase"])
    );
    assert_eq!(doc["checks"], 4);
}

#[test]
fn saved_test_instances_require_a_plan_at_dispatch() {
    let p = TestProject::new();
    let data = inventory(&p);
    let test = named(&data["commands"], "test");
    let selection = &test["plan_input"]["instance"];
    assert!(
        data["argument_rules"]["instance_commands"]
            .as_array()
            .unwrap()
            .contains(&json!("test"))
    );
    assert_eq!(
        test["runtime_constraints"]["requires"]["--instance"],
        "--plan"
    );
    assert!(test["requires"].get("--instance").is_none());
    assert_eq!(selection["mode"], "concrete");
    assert_eq!(
        selection["must_match"],
        json!(["resolved_top", "effective_parameters"])
    );
    assert_eq!(selection["overrides_plan"], false);

    p.write("skid_test.syl", SKID);
    p.write("skid_plan_test.json", guide_block("json", "\"observe\""));
    let path = "skid_instance_test.json";
    success(&p.run(
        "",
        &[
            "instance",
            "skid_test.syl",
            "--top",
            "CheckedSkid",
            "--out",
            path,
        ],
    ));
    for args in [
        ["test", "skid_test.syl", "--instance", path],
        ["--instance", path, "test", "skid_test.syl"],
    ] {
        let out = p.run("", &[&args[..], &["--machine", "--json"]].concat());
        failure(&out);
        let rejected = report(&out);
        assert_eq!(rejected["status"], "failure");
        assert_eq!(rejected["diagnostics"][0]["code"], "E_CLI");
        assert!(rejected.get("test_status").is_none());

        let out = p.run(
            "",
            &[
                &args[..],
                &["--machine", "--json", "--plan", "skid_plan_test.json"],
            ]
            .concat(),
        );
        success(&out);
        assert!(report(&out).get("test_status").is_none());
        let result: Value = serde_json::from_slice(&out.stdout).unwrap();
        verify(
            output(&data, "test", "stdout", &["--plan", "--machine"]),
            &result,
        );
        assert_eq!(result["status"], "PASS");
        assert_eq!(result["observations"]["second"]["value"], "00100010");
    }
}

#[test]
fn host_properties_are_in_the_inventory_and_reproducible_job() {
    let p = TestProject::new();
    let data = inventory(&p);
    p.write("register_test.syl", guide_block("syl", "cell Register"));
    p.write("delay_test.json", guide_block("json", "\"delay\""));
    p.write("capture_test.json", guide_block("json", "\"captured\""));
    for (mode, document, job, goal) in [
        ("prove", "delay_test.json", "proof", Value::Null),
        (
            "cover",
            "delay_test.json",
            "output",
            json!({"kind":"output_high","port":"q"}),
        ),
        (
            "cover",
            "capture_test.json",
            "capture",
            json!({"kind":"property","name":"captured"}),
        ),
    ] {
        let command = named(&data["commands"], mode);
        let spec = &command["properties_input"];
        assert_eq!(spec["option"], "--properties");
        let schema = schema(&spec["schema_path"]);
        assert_eq!(
            schema["properties"]["schema_version"]["const"],
            spec["schema_version"]
        );
        assert_eq!(
            spec["kinds"].as_array().unwrap().contains(&json!("cover")),
            mode == "cover"
        );
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_sylc"));
        cmd.current_dir(&p.0).env("PATH", &p.0).args([
            mode,
            "register_test.syl",
            "--top",
            "Register",
            "--properties",
            document,
            "--out-dir",
            job,
            "--json",
            JSON,
        ]);
        if goal["kind"] == "output_high" {
            cmd.args(["--goal", "q"]);
        }
        let contract = output(&data, mode, "stdout", &["--properties"]);
        if let Some(kind) = goal["kind"].as_str() {
            assert_fields(&goal, &contract["goal_fields_by_kind"][kind]);
            assert_eq!(
                command["runtime_constraints"]["exactly_one_goal"]["file_arg"],
                "--properties"
            );
        }
        let out = cmd.output().unwrap();
        assert_eq!(out.status.code(), Some(1), "{out:?}");
        let doc: Value = serde_json::from_slice(&out.stdout).unwrap();
        verify(contract, &doc);
        assert_eq!(doc["goal"], goal);
        let dir = p.0.join(job);
        let properties = read(&dir.join("properties.json"));
        let file = output(&data, mode, "file", &["--properties", "properties.json"]);
        assert_eq!(file["schema_path"], spec["schema_path"]);
        verify(file, &properties);
        verify(
            output(&data, mode, "file", &["--properties", "result.json"]),
            &read(&dir.join("result.json")),
        );
        assert_eq!(doc["status"], "missing_tool");
        assert_eq!(doc["properties"], properties);
        assert_eq!(doc["properties_sha256"].as_str().unwrap().len(), 64);
    }
    for select in [
        &["prove"][..],
        &["prove", "--bmc"],
        &["cover", "--goal", "q"],
    ] {
        let args = [
            select,
            &[
                "register_test.syl",
                "--top",
                "Register",
                "--properties",
                "capture_test.json",
                "--json",
                "--machine",
                "--out-dir",
                "rejected",
            ],
        ]
        .concat();
        let out = p.run("", &args);
        failure(&out);
        assert_eq!(report(&out)["diagnostics"][0]["code"], "E_FORMAL");
        assert!(!p.0.join("rejected").exists());
    }
}
