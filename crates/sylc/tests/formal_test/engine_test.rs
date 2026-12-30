use super::*;
use std::os::unix::fs::PermissionsExt;

fn executable(project: &Project, tool: &str, body: &str) {
    project.write(tool, &format!("#!/bin/sh\n{body}\n"));
    fs::set_permissions(
        project.0.path().join(tool),
        fs::Permissions::from_mode(0o755),
    )
    .unwrap();
}

fn cover(probe: &str, job: &str, expected: &str) -> (Project, Value) {
    let p = Project::new(SIMPLE);
    for tool in ["yosys", "yosys-smtbmc", "yices-smt2"] {
        executable(&p, tool, "exit 1");
    }
    executable(
        &p,
        "sby",
        &format!("if [ \"$1\" = --version ]; then\n{probe}\nexit 0\nfi\n{job}"),
    );
    let out = p
        .command(&[
            "cover",
            "--goal",
            "y",
            "--top",
            "Top",
            "--out-dir",
            "job",
            "--timeout",
            "1",
        ])
        .env("PATH", p.0.path())
        .output()
        .unwrap();
    (p, result(&out, expected, false))
}

#[test]
fn cover_assert_is_requested_from_sby_055_onward() {
    for (version, explicit) in [
        ("v0.51-6-gff98e51", false),
        ("v0.54", false),
        ("v0.55", true),
        ("v0.69", true),
        ("v1.0.0", true),
    ] {
        let (p, _) = cover(
            &format!("echo 'SBY {version}'"),
            "/bin/mkdir run; echo UNKNOWN 4 0 >run/status; exit 4",
            "unknown",
        );
        let config = p.read("job/formal.sby");
        assert_eq!(config.contains("cover_assert on\n"), explicit, "{version}");
        assert!(config.contains("select -assert-count 1 t:$assert"));
    }
}

#[test]
fn invalid_or_hung_sby_version_probe_cannot_launch_cover() {
    for (probe, expected) in [
        ("echo 'unversioned SBY'", "error"),
        ("echo 'SBY v0-55'", "error"),
        ("echo 'SBY v0.69'; exit 2", "error"),
        ("exec /bin/sleep 15", "timeout"),
    ] {
        let (p, _) = cover(probe, "echo unexpected >started", expected);
        assert!(!p.0.path().join("job/started").exists());
        assert!(p.read("job/formal.sby").contains("cover_assert on\n"));
    }
}

#[test]
fn successful_cover_summary_without_smt_assertions_still_fails() {
    let (_, verdict) = cover(
        "echo 'SBY v0.69'",
        r#"
        /bin/mkdir -p run/engine_0 run/model
        echo 'PASS 0 0' >run/status
        echo 'engine_0 (smtbmc --presat yices) returned pass' >run/PASS
        echo '; yosys-smt2-cover 0 witness harness.sv:2' >run/model/design_smt2.smt2
    "#,
        "error",
    );
    assert!(
        verdict["message"]
            .as_str()
            .unwrap()
            .contains("expected assertions")
    );
}

fn memory_args(out: &str) -> [&str; 9] {
    [
        "cover",
        "--top",
        "Top",
        "--goal",
        "y",
        "--depth",
        "5",
        "--out-dir",
        out,
    ]
}

// Read three addresses in one bank and write only to the other bank.
// SMTBMC leaves the three never-read initial words unspecified. With the
// higher bank written, YW omits those leading '?' bits altogether.
fn memory_cover(read_high: bool) -> (Project, Value) {
    let bank = if read_high { 16 } else { 0 };
    let p = Project::new(&format!(
        r#"
        cell Top(clk: in Clock, rst: in Reset, d: in UInt<8>) -> y: Bit {{
            mem words: [32] UInt<8>
            reg cur: UInt<5> reset(rst, 0)
            next cur := cur + 1
            signal addr: UInt<5> := select priority {{ not rst => cur, default => 0, }}
            signal rd: UInt<5> := addr xor {bank}
            signal wr: UInt<5> := rd xor 16
            mem_write(words, clk, 1, wr, d)
            y := (words[rd] eq 1) and (addr eq 1)
        }}
    "#
    ));
    let verdict = result(&p.run(&memory_args("job")), "covered", true);
    assert_eq!(verdict["cover_cycle"], 3);
    assert_eq!(verdict["unspecified_initial_memory_bits"], 24);
    let witness = serde_json::from_str(&p.read("job/run/engine_0/trace0.yw")).unwrap();
    (p, witness)
}

#[test]
fn real_cover_accepts_only_unobserved_initial_memory_words_in_both_yw_encodings() {
    if !tools_available() {
        return;
    }
    for high in [false, true] {
        let (_p, trace) = memory_cover(high);
        let bits = trace["steps"][0]["bits"].as_str().unwrap();
        assert_eq!(bits.matches('?').count(), if high { 24 } else { 0 });
        let total = trace["signals"]
            .as_array()
            .unwrap()
            .iter()
            .map(|field| field["width"].as_u64().unwrap())
            .sum::<u64>();
        assert_eq!(total - bits.len() as u64, if high { 0 } else { 24 });
    }
}

#[test]
fn real_cover_evidence_rejects_corrupt_memory_metadata_or_unknown_input() {
    if !tools_available() {
        return;
    }
    let (p, trace) = memory_cover(true);
    // Reprocess the original PASS result with one artifact corrupted.
    for tool in ["yosys", "yosys-smtbmc", "yices-smt2"] {
        executable(&p, tool, "exit 1");
    }
    executable(&p, "sby", "exec /bin/cp -R ../job/run run");
    let reject = |name: &str, file: &str, content: &str| {
        let path = format!("job/run/{file}");
        let original = p.read(&path);
        assert_ne!(original, content);
        p.write(&path, content);
        let out = p
            .command(&memory_args(name))
            .env("PATH", p.0.path())
            .output()
            .unwrap();
        p.write(&path, &original);
        let verdict = result(&out, "error", false);
        assert_eq!(report(&out)["diagnostics"][0]["code"], "E_FORMAL_ENGINE");
        assert!(
            verdict["message"].as_str().unwrap().contains("witness"),
            "{name}: {verdict}"
        );
    };
    let yw = "engine_0/trace0.yw";
    let bits = trace["steps"][0]["bits"].as_str().unwrap();
    for (name, changed) in [
        ("partial", bits.replacen('?', "0", 1)),
        ("nonbinary", bits.replacen('?', "x", 1)),
        ("known-word", format!("????????{}", &bits[8..])),
        ("truncated", bits[8..].to_string()),
        ("input", format!("{}?0", &bits[..bits.len() - 2])),
    ] {
        let mut bad = trace.clone();
        bad["steps"][0]["bits"] = changed.into();
        reject(name, yw, &bad.to_string());
    }
    let mut bad = trace.clone();
    bad["steps"][1]["bits"] = "????????0".into();
    reject("later", yw, &bad.to_string());

    let word = trace["signals"]
        .as_array()
        .unwrap()
        .iter()
        .position(|s| s["path"][2] == "\\[0]")
        .unwrap();
    for (name, segment, value) in [
        ("wrong-name", 1, "\\wrong"),
        ("wrong-address", 2, "\\[32]"),
        ("noncanonical", 2, "\\[00]"),
    ] {
        let mut bad = trace.clone();
        bad["signals"][word]["path"][segment] = value.into();
        reject(name, yw, &bad.to_string());
    }
    let mut bad = trace.clone();
    bad["signals"][word]["width"] = 7.into();
    bad["steps"][0]["bits"] = bits.replacen('?', "", 1).into();
    reject("wrong-width", yw, &bad.to_string());
    let mut bad = trace.clone();
    bad["signals"][word]["init_only"] = false.into();
    reject("runtime", yw, &bad.to_string());
    let smt = "model/design_smt2.smt2";
    let model = p.read(&format!("job/run/{smt}"));
    reject(
        "initialized",
        smt,
        &model.replace("\"width\": 256", "\"width\": 7"),
    );
    let vcd = "engine_0/trace0.vcd";
    let dump = p.read(&format!("job/run/{vcd}"));
    reject("observed", vcd, &dump.replace("bxxxxxxxx ", "b00000000 "));
}

#[test]
fn host_evidence_must_point_to_the_right_harness_declaration() {
    if !tools_available() {
        return;
    }
    let p = Project::new(SIMPLE);
    let cmd = |out: &str| {
        p.command(&[
            "prove",
            "--bmc",
            "--top",
            "Top",
            "--properties",
            "props_test.json",
            "--out-dir",
            out,
        ])
    };
    let props = |bits: &str| {
        p.write(
            "props_test.json",
            &json!({"schema_version":1,"properties":[
                {"name":"first","kind":"assert","expr":{"bits":"1"}},
                {"name":"second","kind":"assert","expr":{"bits":bits}}
            ]})
            .to_string(),
        )
    };
    props("1");
    result(&cmd("good").output().unwrap(), "bounded", true);
    props("0");
    let failure = result(&cmd("bad").output().unwrap(), "failed", false);
    assert_eq!(
        failure["native_replay"]["failure"]["path"],
        "property.second"
    );
    for tool in ["yosys", "yosys-smtbmc", "yices-smt2"] {
        executable(&p, tool, "exit 1");
    }
    let run = |src: &str, exit: i32, out: &str, status: &str| {
        executable(
            &p,
            "sby",
            &format!("/bin/cp -R ../{src}/run run; exit {exit}"),
        );
        result(
            &cmd(out).env("PATH", p.0.path()).output().unwrap(),
            status,
            false,
        )
    };
    let harness = p.read("bad/harness.sv");
    let line = |name: &str| {
        let n = harness.lines().position(|l| l.ends_with(name)).unwrap() + 1;
        format!("harness.sv:{n}.")
    };
    let replace = |path: &str| {
        let original = p.read(path);
        let edited = original.replace(&line("property.second"), &line("property.first"));
        assert_ne!(original, edited);
        p.write(path, &edited);
    };
    let log = "bad/run/engine_0/logfile.txt";
    let original = p.read(log);
    replace(log);
    let verdict = run("bad", 2, "wrong_site", "failed");
    assert_eq!(verdict["native_replay"]["status"], "unavailable");
    assert!(!p.0.path().join("wrong_site/counterexample.json").exists());
    let earlier = format!(
        "Assert failed in SylFormalHarness: {}1-1.3 (first) (step 1)\n",
        line("property.first")
    );
    p.write(log, &format!("{earlier}{original}"));
    let verdict = run("bad", 2, "wrong_cycle", "failed");
    assert_eq!(verdict["native_replay"]["status"], "unavailable");
    p.write(log, &original.replace("Status: failed", "Status: passed"));
    run("bad", 2, "contradictory", "error");
    props("1");
    replace("good/run/model/design_smt2.smt2");
    let verdict = run("good", 0, "wrong_model", "error");
    assert!(
        verdict["message"]
            .as_str()
            .unwrap()
            .contains("property sources")
    );
}
