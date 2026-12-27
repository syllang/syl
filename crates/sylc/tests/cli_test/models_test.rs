use super::*;

const PEER: &str = include_str!("model_peer_test.py");
const IP: &str = "
extern cell External(d:in Bit, y:out Bit)
cell Top(d:in Bit, y:out Bit) {
    let ip = place External(d:d, y:y)
}";

fn invoke(p: &TestProject, args: &[&str]) -> Output {
    let mut command = vec![
        "sim",
        "top.syl",
        "--top",
        "Top",
        "--diagnostics-format",
        "json",
    ];
    command.extend(args);
    p.run("", &command)
}

fn fails(p: &TestProject, args: &[&str], expected: &str) {
    let output = invoke(p, args);
    failure(&output);
    let json = report(&output);
    let diag = &json["diagnostics"][0];
    assert_eq!(diag["code"], "E_SIM", "{args:?} {json}");
    assert!(
        diag["message"].as_str().unwrap().contains(expected),
        "{args:?} {json}"
    );
}

fn log(p: &TestProject, name: &str) -> Vec<Value> {
    fs::read_to_string(p.0.join(format!("{name}.jsonl")))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

#[test]
fn extern_models_are_opt_in_and_preflight_all_bindings_before_launch() {
    let p = TestProject::new();
    p.write("top.syl", IP);
    let model = p.write("ip.py", PEER);
    fs::hard_link(&model, p.0.join("linked.vcd")).unwrap();
    fails(&p, &[], "unregistered extern cell Top.ip");
    fails(&p, &["--extern-model", "ip.py"], "TOP.INSTANCE=FILE");
    fails(
        &p,
        &["--extern-model", "Top.other=ip.py"],
        "unknown extern instance",
    );
    fails(&p, &["--extern-model", "Top.ip=gone.py"], "gone.py");
    fails(
        &p,
        &["--extern-model", "Top.ip=ip.py; touch injected"],
        "ip.py; touch injected",
    );
    fails(&p, &["--model-timeout-ms", "1"], "requires");
    for (flag, value, message) in [
        ("--model-timeout-ms", "0", "at least 1"),
        ("--extern-model", "Top.ip=ip.py", "duplicate"),
        ("--vcd", "linked.vcd", "refers to input"),
        ("--batch", "1", "conflicts"),
        ("--backend", "cpu-jit", "require --backend"),
        ("--stimulus", "gone.json", "gone.json"),
    ] {
        fails(
            &p,
            &["--extern-model", "Top.ip=ip.py", flag, value],
            message,
        );
    }
    p.write(
        "top.syl",
        "
        extern cell External(d:in Bit, y:out Bit)
        cell Top(d:in Bit,y:out Bit) {
            signal tmp: Bit
            let ip = place External(d:d, y:tmp)
            let second = place External(d:tmp, y:y)
        }",
    );
    fails(
        &p,
        &["--extern-model", "Top.ip=ip.py"],
        "missing --extern-model for Top.second",
    );
    assert!(!p.0.join("Top.ip.jsonl").exists());
    assert!(!p.0.join("injected").exists());
    assert_eq!(fs::read_to_string(model).unwrap(), PEER);
}

#[test]
fn independent_extern_processes_sample_with_native_registers_and_reinitialize() {
    let p = TestProject::new();
    p.write(
        "top.syl",
        "
        extern cell Lane<W:nat>(clk:in Clock,d:in UInt<W>,q:out UInt<W>)
        cell Top(clk:in Clock,d:in UInt<70>,y:out UInt<70>,native:out UInt<70>){
            signal middle:UInt<70>
            let front = place Lane<70>(clk:clk,d:d,q:middle)
            let back = place Lane<70>(clk:clk,d:middle,q:y)
            reg last:UInt<70>
            next last:=middle
            native:=last
        }",
    );
    p.write("path with spaces/flop.py", PEER);
    let mixed = "10xz01z".repeat(10);
    let unknown = "x".repeat(70);
    p.write(
        "stim.json",
        &json!([
            {"drive":{"d":mixed}, "clocks":["clk"], "expect":{"y":unknown,"native":unknown}},
            {"drive":{"d":1}, "clocks":["clk"], "expect":{"y":mixed,"native":mixed}},
            {"clocks":["clk"], "expect":{"y":1,"native":1}}
        ])
        .to_string(),
    );
    for _ in 0..2 {
        let output = invoke(
            &p,
            &[
                "--extern-model",
                "Top.back=path with spaces/flop.py",
                "--extern-model",
                "Top.front=path with spaces/flop.py",
                "--stimulus",
                "stim.json",
                "--backend",
                "cpu-ref",
            ],
        );
        success(&output);
        assert_eq!(report(&output)["diagnostics"], json!([]));
    }
    let front = log(&p, "Top.front");
    assert_eq!(front[0]["parameters"], json!({"W":70}));
    assert_eq!(front[0]["role"], "extern");
    assert_eq!(
        front[0]["ports"]["clk"],
        json!({"width":1, "direction":"in","clock":true})
    );
    assert_eq!(
        front[0]["ports"]["q"],
        json!({"width":70, "direction":"out","clock":false})
    );
    assert_eq!(front[1]["inputs"], json!({"clk":"0","d":mixed}));
    assert_eq!(front[1]["clock_changes"], json!({}));
    assert_eq!(
        front[2]["clock_changes"],
        json!({"clk":{"from":"0","to":"1"}})
    );
    assert_eq!(
        front[3]["clock_changes"],
        json!({"clk":{"from":"1","to":"0"}})
    );
    // No extra combinational call when every input is unchanged.
    assert_eq!(front.len(), 20);
    assert_eq!(front[9]["op"], "finish");
    assert_eq!(&front[..10], &front[10..]);
}

#[test]
fn extern_inout_samples_resolved_pins_and_supplies_its_own_drive() {
    let p = TestProject::new();
    p.write(
        "top.syl",
        "
        extern cell Pad(en:in Bit,pad:inout Bit)
        cell Top(en:in Bit,pad:inout Bit){let ip=place Pad(en:en,pad:pad)}",
    );
    p.write("pad.py", PEER);
    p.write(
        "stim.json",
        &json!([
            {"drive":{"en":1,"pad":"z"},"expect":{"pad":1}},
            {"drive":{"pad":0},"expect":{"pad":"x"}},
            {"drive":{"en":0},"expect":{"pad":0}},
            {"drive":{"pad":"z"},"expect":{"pad":"z"}}
        ])
        .to_string(),
    );
    success(&invoke(
        &p,
        &["--extern-model", "Top.ip=pad.py", "--stimulus", "stim.json"],
    ));
    let events = log(&p, "Top.ip");
    assert_eq!(events[1]["inputs"]["pad"], "z");
    assert_eq!(events[2]["inputs"]["pad"], "1");
    assert_eq!(events[3]["inputs"]["pad"], "x");
}

#[test]
fn malformed_frames_incomplete_or_ambiguous_values_and_exit_errors_fail_closed() {
    let p = TestProject::new();
    p.write("top.syl", IP);
    for (mode, message) in [
        ("bad_init", "model init #0: unexpected model output"),
        ("bad_finish", "model finish #2: unexpected model output"),
        ("bad_seq", "seq 1"),
        ("bad_version", "version 1"),
        ("bad_field", "unknown field"),
        ("invalid", "invalid model reply"),
        ("array", "expected a JSON object"),
        ("partial", "unexpected EOF"),
        ("oversized", "exceeds"),
        ("crash", "early exit"),
        ("error", "bad vector"),
        ("missing", "missing model output"),
        ("null", "reply is missing outputs"),
        ("duplicate", "duplicate port y"),
        ("extra", "unexpected model output"),
        ("short", "width 1"),
        ("wide", "width 1"),
        ("digit", "01xz"),
        ("type", "invalid model reply"),
        ("bad_exit", "23"),
        ("trailing", "extra output"),
    ] {
        p.write(&format!("{mode}.py"), PEER);
        fails(
            &p,
            &["--extern-model", &format!("Top.ip={mode}.py")],
            message,
        );
    }
}

#[test]
fn timeout_covers_reads_writes_and_shutdown() {
    let p = TestProject::new();
    p.write("top.syl", IP);
    // Allow for interpreter startup on busy hosts and check the exact
    // operation, so an initialization timeout cannot masquerade as success.
    for (mode, op) in [
        ("stall", "eval #1"),
        ("hang", "finish #2"),
        ("block_write", "eval #1"),
    ] {
        if mode == "block_write" {
            p.write(
                "top.syl",
                "
                extern cell Wide(d:in UInt<1048576>,y:out Bit)
                cell Top(d:in UInt<1048576>,y:out Bit){let ip=place Wide(d:d,y:y)}",
            );
        }
        p.write(&format!("{mode}.py"), PEER);
        let start = std::time::Instant::now();
        fails(
            &p,
            &[
                "--extern-model",
                &format!("Top.ip={mode}.py"),
                "--model-timeout-ms",
                "2000",
            ],
            &format!("model {op}: model timed out after 2000 ms"),
        );
        assert!(start.elapsed().as_secs() < 20, "did not interrupt {mode}");
    }
}

#[test]
fn a_top_extern_receives_typed_parameters_and_simultaneous_clock_changes() {
    let p = TestProject::new();
    p.write(
        "top.syl",
        "
        extern cell Top<A:Domain,B:Domain,EN:bool=true,>(
            a:in Clock<A>,b:in Clock<B>,d:in Bit,y:out Bit)",
    );
    p.write("echo.py", PEER);
    p.write(
        "stim.json",
        &json!([
            {"drive":{"d":"z"}, "clocks":["b","a"], "expect":{"y":"z"}},
            {"drive":{"d":"x"}, "clocks":["b"], "expect":{"y":"x"}}
        ])
        .to_string(),
    );
    success(&invoke(
        &p,
        &["--extern-model", "Top=echo.py", "--stimulus", "stim.json"],
    ));
    let events = log(&p, "Top");
    assert_eq!(events[0]["parameters"], json!({"EN":true}));
    assert_eq!(
        events[2]["clock_changes"],
        json!({
            "a":{"from":"0","to":"1"}, "b":{"from":"0","to":"1"}
        })
    );
    assert_eq!(
        events[5]["clock_changes"],
        json!({"b":{"from":"0","to":"1"}})
    );
}

#[path = "reference_test.rs"]
mod reference_test;

#[test]
fn python_peers_can_import_siblings_without_importing_from_cwd_or_pythonpath() {
    let p = TestProject::new();
    p.write("top.syl", IP);
    p.write("peers/sibling_test.py", PEER);
    p.write(
        "peers/main_test.py",
        r#"
from importlib.util import find_spec
from sibling_test import run
if find_spec("syl_model_cwd_test") or find_spec("syl_model_injected_test"):
    raise RuntimeError("unexpected import path")
run("echo")
"#,
    );
    p.write("syl_model_cwd_test.py", "");
    p.write("other/syl_model_injected_test.py", "");
    p.write("other/sitecustomize.py", "open('loaded', 'w').close()");
    let output = Command::new(env!("CARGO_BIN_EXE_sylc"))
        .current_dir(&p.0)
        .env("PYTHONPATH", p.0.join("other"))
        .args([
            "sim",
            "top.syl",
            "--top",
            "Top",
            "--extern-model",
            "Top.ip=peers/main_test.py",
        ])
        .output()
        .unwrap();
    success(&output);
    assert!(!p.0.join("loaded").exists());
    assert!(!p.0.join("peers/__pycache__").exists());
}

#[test]
fn signed_memory_initializers_reach_the_extern_as_complete_packed_words() {
    let p = TestProject::new();
    p.write(
        "top.syl",
        "
        extern cell SignedTap(clk:in Clock,d:in SInt<65>,q:out SInt<65>)
        cell Top(clk:in Clock,addr:in UInt<1>)->q:SInt<65> {
            mem words:[2] SInt<65>=[-1,-0x1_0000_0000_0000_0000]
            signal selected:SInt<65>:=mem_read_comb(words,addr)
            let ip=place SignedTap(clk:clk,d:selected,q:q)
        }",
    );
    p.write("flop.py", PEER);
    let minus_one = "1".repeat(65);
    let minimum = format!("1{}", "0".repeat(64));
    p.write(
        "steps.json",
        &json!([
            {"drive":{"addr":0}, "clocks":["clk"], "expect":{"q":minus_one}},
            {"drive":{"addr":1}, "clocks":["clk"], "expect":{"q":minimum}}
        ])
        .to_string(),
    );
    success(&invoke(
        &p,
        &[
            "--extern-model",
            "Top.ip=flop.py",
            "--stimulus",
            "steps.json",
            "--fail-on-x",
        ],
    ));
    let calls = log(&p, "Top.ip");
    assert_eq!(calls[1]["inputs"]["d"], minus_one);
    assert_eq!(calls[4]["inputs"]["d"], minimum);
}

#[test]
fn canonical_extern_top_needs_a_model_and_remains_ineligible_for_emit_and_inspect() {
    let p = TestProject::new();
    p.write("top.syl", "extern cell Top(d:in Bit, y:out Bit)");
    p.write("echo.py", PEER);
    p.write("steps.json", r#"[{"drive":{"d":1},"expect":{"y":1}}]"#);
    fails(&p, &[], "unregistered extern cell Top");
    assert!(!p.0.join("Top.jsonl").exists());

    success(&p.run(
        "",
        &[
            "sim",
            "top.syl",
            "--top",
            "top.Top",
            "--extern-model",
            "top.Top=echo.py",
            "--stimulus",
            "steps.json",
            "--vcd",
            "top.vcd",
        ],
    ));
    assert_eq!(log(&p, "top.Top")[0]["path"], "top.Top");
    let bytes = fs::read(p.0.join("top.vcd")).unwrap();
    let wave = syl_sim::vcd::VcdReader::new(bytes.as_slice()).unwrap();
    assert!(wave.signals().contains_key("top.Top.y"));

    let calls = log(&p, "top.Top");
    for top in ["top.Top", "Top"] {
        let linked = p.run(
            "",
            &[
                "trace", "top.syl", "--top", top, "--vcd", "top.vcd", "--json",
            ],
        );
        success(&linked);
        let trace: Value = serde_json::from_slice(&linked.stdout).unwrap();
        assert_eq!(trace["vcd"]["provenance"]["status"], "verified");
        let signals = trace["signals"].as_array().unwrap();
        assert_eq!(signals.len(), 2);
        for (signal, port) in signals.iter().zip(["d", "y"]) {
            assert_eq!(signal["path"], format!("{top}.{port}"));
            assert_eq!(signal["vcd_path"], format!("top.Top.{port}"));
            assert_eq!(signal["value"], "1");
            assert!(signal["rtl"].is_null());
            assert!(
                signal["source"]["uri"]
                    .as_str()
                    .unwrap()
                    .ends_with("/top.syl")
            );
        }
    }
    assert_eq!(log(&p, "top.Top"), calls);

    for action in ["emit", "inspect"] {
        let output = p.run(
            "",
            &[
                action,
                "top.syl",
                "--top",
                "top.Top",
                "--diagnostics-format=json",
            ],
        );
        failure(&output);
        assert!(output.stdout.is_empty());
        let errors = report(&output);
        let message = errors["diagnostics"][0]["message"].as_str().unwrap();
        assert!(
            message.contains("extern") && message.contains("top.Top"),
            "{errors}"
        );
    }
}
