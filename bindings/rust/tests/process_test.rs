//! Isolate wire-level failures without requiring a solver or modifying sylc.
#![cfg(unix)]

use std::{fs, time::Duration};
use syltest::{Design, Error, Result};

fn script(body: &str) -> (tempfile::TempDir, Design) {
    let scratch = tempfile::tempdir().unwrap();
    // Let a stable shell open the fixture as data. Executing a fresh file
    // directly can fail with ETXTBSY while other test threads spawn tools.
    for command in ["sim", "prove", "cover", "replay"] {
        fs::write(scratch.path().join(command), body).unwrap();
    }
    let design = Design::new("test.syl", "Top")
        .cwd(scratch.path())
        .sylc("/bin/sh");
    (scratch, design)
}

fn serve(body: &str) -> (tempfile::TempDir, Design) {
    let ready = serde_json::json!({
        "event":"ready","schema_version":1,"top":"Top","ports":[],
        "source_sha256":"0".repeat(64),"memory_sha256":"a".repeat(64),
        "strict_unique":false,"fail_on_x":false
    });
    script(&format!("echo '{ready}'\n{body}"))
}

#[test]
fn unresponsive_tool_is_reaped_without_retry() -> Result<()> {
    let (tmp, design) = serve("read -r line\nexec sleep 10");
    let trace = tmp.path().join("timeout.jsonl");
    let mut dut = design
        .simulator()
        .record(&trace)
        .timeout(Duration::from_secs(1))
        .open()?;
    assert!(matches!(dut.peek("x"), Err(Error::Timeout(_))));
    assert!(matches!(dut.peek("x"), Err(Error::Closed)));
    dut.close()?;
    assert_eq!(fs::read_to_string(trace)?.lines().count(), 1);
    Ok(())
}

#[test]
fn no_state_can_be_reused_after_an_invalid_reply() -> Result<()> {
    let (_tmp, design) = serve(
        r#"read -r line
echo '{"ok":true,"cycle":0,"step":1,"values":{"x":"1","x":"0"}}'"#,
    );
    let mut dut = design.sim()?;
    assert!(matches!(dut.peek("x"), Err(Error::Protocol(_))));
    assert!(!dut.is_open());
    Ok(())
}

#[test]
fn a_failed_shutdown_is_not_a_complete_recording() -> Result<()> {
    let (tmp, design) = serve(
        r#"read -r line
echo '{"ok":true}'
echo 'failed to flush' >&2
exit 1"#,
    );
    let trace = tmp.path().join("shutdown.jsonl");
    let dut = design.simulator().record(&trace).open()?;
    let error = dut.close().unwrap_err();
    assert!(error.to_string().contains("failed to flush"));
    assert_eq!(fs::read_to_string(trace)?.lines().count(), 1);
    Ok(())
}

fn proof() -> serde_json::Value {
    serde_json::json!({
        "schema_version":1, "top":"Top", "status":"proved", "mode":"prove",
        "message":"proof", "depth":16, "out_dir":"result", "goal":null,
        "solver":"yices", "timeout_seconds":60, "parameters":{}, "assertions":["Top.assert[0]"],
        "environment":{"synchronous_reset":null,"hold_valid_and_payload_after_stall":[]}
    })
}

#[test]
fn solver_error_is_distinct_from_a_failed_assertion() -> Result<()> {
    let mut message = proof();
    message["status"] = "missing_tool".into();
    message["message"] = "solver is missing".into();
    let (_tmp, design) = script(&format!("echo '{message}'\nexit 1"));
    let report = design.formal().prove()?;
    report.require(syltest::formal::Status::MissingTool)?;
    assert!(report.counterexample().is_err());
    Ok(())
}

#[test]
fn nonzero_exit_cannot_be_claimed_as_a_proof() {
    let message = proof();
    let (_tmp, design) = script(&format!("echo '{message}'\nexit 1"));
    assert!(matches!(design.formal().prove(), Err(Error::Protocol(_))));
    let (_tmp, design) = script(&format!("echo '{message}'\nexit 0"));
    assert!(matches!(design.formal().bmc(), Err(Error::Protocol(_))));
}

#[test]
fn inconsistent_memory_metadata_ends_the_session() -> Result<()> {
    let sample = serde_json::json!({
        "ok":true, "cycle":0, "step":0, "path":"Top.words", "depth":4,
        "canonical_path":"project.Top.words", "address":0, "width":8, "words":["00010001"]
    });
    for (field, invalid) in [
        ("path", serde_json::json!("Top.other")),
        ("path", serde_json::json!("words")),
        ("step", serde_json::json!(2)),
        ("cycle", serde_json::json!(1)),
        ("depth", serde_json::json!(0)),
        ("address", serde_json::json!(1)),
        ("width", serde_json::json!(7)),
        ("words", serde_json::json!(["00010001", "xxxxxxxx"])),
    ] {
        let mut reply = sample.clone();
        reply[field] = invalid;
        let (_tmp, design) = serve(&format!("read -r line\necho '{reply}'"));
        let mut dut = design.sim()?;
        assert!(
            matches!(dut.memory("words", 0), Err(Error::Protocol(_))),
            "{field}"
        );
        assert!(!dut.is_open());
    }
    Ok(())
}

#[test]
fn successful_proof_requires_the_submitted_property_document() {
    let mut message = proof();
    let run = |msg: &serde_json::Value| {
        let (_tmp, design) = script(&format!("echo '{msg}'\nexit 0"));
        design
            .formal()
            .assert("checked", syltest::formal::port("a"))
            .prove()
    };
    assert!(matches!(run(&message), Err(Error::Protocol(_))));
    message["properties"] = serde_json::json!({
        "schema_version":1,
        "properties":[{"name":"checked","kind":"assert","expr":{"port":"b"}}]
    });
    assert!(matches!(run(&message), Err(Error::Protocol(_))));
}

#[test]
fn proof_cannot_silently_change_the_job_or_add_assumptions() -> Result<()> {
    let mut message = proof();
    message["parameters"] = serde_json::json!({"WIDTH":8,"INJECT":true});
    let run = |msg: &serde_json::Value| {
        let (_tmp, design) = script(&format!("echo '{msg}'\nexit 0"));
        design
            .param("WIDTH", "08")
            .param("INJECT", true)
            .formal()
            .out_dir("result")
            .prove()
    };
    run(&message)?.require(syltest::formal::Status::Proved)?;
    for (field, invalid) in [
        ("/parameters/WIDTH", serde_json::json!(9)),
        ("/parameters/INJECT", serde_json::json!(1)),
        ("/solver", serde_json::json!("z3")),
        ("/timeout_seconds", serde_json::json!(20)),
        ("/depth", serde_json::json!(17)),
        ("/out_dir", serde_json::json!("elsewhere")),
        (
            "/environment/hold_valid_and_payload_after_stall",
            serde_json::json!(["up"]),
        ),
        (
            "/goal",
            serde_json::json!({"kind":"output_high","port":"ok"}),
        ),
    ] {
        let mut changed = message.clone();
        *changed.pointer_mut(field).unwrap() = invalid;
        assert!(matches!(run(&changed), Err(Error::Protocol(_))), "{field}");
    }
    let (_tmp, design) = script(&format!("echo '{message}'\nexit 0"));
    assert!(matches!(
        design.formal().reset_cycles(2).prove(),
        Err(Error::Protocol(_))
    ));
    Ok(())
}

#[test]
fn a_clock_free_settle_cannot_claim_an_extra_cycle() -> Result<()> {
    let (_tmp, design) = serve(
        r#"read -r line
echo '{"ok":true,"cycle":1,"step":1,"values":{"x":"1"}}'"#,
    );
    let mut dut = design.sim()?;
    assert!(matches!(dut.peek("x"), Err(Error::Protocol(_))));
    assert!(!dut.is_open());
    Ok(())
}

fn ending(terminal: bool, tail: &str) -> (tempfile::TempDir, Design) {
    let reply = if terminal {
        serde_json::json!({
            "ok":false,"step":1,"cycle":0,"terminal":true,
            "error":{"code":"mismatch","message":"wrong value","phase":"expect",
                     "path":"q","expected":"1","actual":"0"}
        })
    } else {
        serde_json::json!({"ok":true})
    };
    serve(&format!("read -r line\necho '{reply}'\n{tail}"))
}

fn record_end(design: &Design, terminal: bool, path: &std::path::Path) -> Result<()> {
    let mut dut = design
        .simulator()
        .record(path)
        .timeout(Duration::from_secs(1))
        .open()?;
    if terminal {
        dut.expect("q", 1)
    } else {
        dut.close()
    }
}

#[test]
fn final_reply_is_verified_through_eof_and_process_exit() -> Result<()> {
    for terminal in [false, true] {
        let status = u8::from(terminal);
        let (tmp, clean) = ending(terminal, &format!("exit {status}"));
        let trace = tmp.path().join("complete.jsonl");
        let outcome = record_end(&clean, terminal, &trace);
        if terminal {
            assert_eq!(outcome.unwrap_err().failure().unwrap().code, "mismatch");
        } else {
            outcome?;
        }
        let replay = clean.simulator().replay(&trace)?;
        assert_eq!(replay.failure.is_some(), terminal);
        for tail in [
            format!("echo '{{\"ok\":true}}'\nexit {status}"),
            format!("printf ' '\nexit {status}"),
            format!("printf '{{'\nexit {status}"),
            format!("exit {}", 1 - status),
            "exit 2".into(),
            "kill -TERM $$".into(),
        ] {
            let (bad, tool) = ending(terminal, &tail);
            let incomplete = bad.path().join("incomplete.jsonl");
            let error = record_end(&tool, terminal, &incomplete).unwrap_err();
            assert!(
                matches!(error, Error::Protocol(_) | Error::Process { .. }),
                "{tail}: {error}"
            );
            assert_eq!(
                fs::read_to_string(&incomplete)?.lines().count(),
                1 + usize::from(terminal)
            );
            assert!(
                matches!(tool.simulator().replay(&trace), Err(Error::Recording(_))),
                "{tail}"
            );
        }
    }
    Ok(())
}

#[test]
fn a_final_reply_does_not_cancel_the_shutdown_deadline() -> Result<()> {
    for terminal in [false, true] {
        // The child can hang before EOF or close stdout and remain alive.
        for tail in ["exec sleep 10", "exec 1>&-\nexec sleep 10"] {
            let (tmp, design) = ending(terminal, tail);
            let trace = tmp.path().join("timeout.jsonl");
            assert!(matches!(
                record_end(&design, terminal, &trace),
                Err(Error::Timeout(_))
            ));
            assert_eq!(
                fs::read_to_string(trace)?.lines().count(),
                1 + usize::from(terminal)
            );
        }
    }
    Ok(())
}

#[test]
fn reports_must_bind_the_saved_instance_and_all_host_assertions() -> Result<()> {
    let saved = serde_json::json!({
        "schema_version":1, "mode":"concrete", "top":"design.Top", "module":"Top",
        "parameters":{"WIDTH":"8","INVERT":true}
    });
    let mut message = proof();
    message["top"] = "design.Top".into();
    message["module"] = "Top".into();
    message["parameters"] = serde_json::json!({"WIDTH":8,"INVERT":true});
    message["properties"] = serde_json::json!({
        "schema_version":1,
        "properties":[{"name":"claim","kind":"assert","expr":{"port":"x"}}]
    });
    message["assertions"] = serde_json::json!(["design.Top.assert[0]", "property.claim"]);
    let run = |msg: &serde_json::Value| {
        let (tmp, _) = script(&format!("echo '{msg}'\nexit 0"));
        fs::write(tmp.path().join("saved_test.json"), saved.to_string())?;
        Design::from_instance("design.syl", "saved_test.json")
            .cwd(tmp.path())
            .sylc("/bin/sh")
            .formal()
            .assert("claim", syltest::formal::port("x"))
            .prove()
    };
    run(&message)?.require(syltest::formal::Status::Proved)?;
    for (field, invalid) in [
        ("top", serde_json::json!("design.Other")),
        ("top", serde_json::json!("other.design.Top")),
        ("module", serde_json::json!("Other")),
        (
            "parameters",
            serde_json::json!({"WIDTH":8,"INVERT":true,"NEW":1}),
        ),
        ("parameters", serde_json::json!({"WIDTH":8,"INVERT":1})),
        ("parameters", serde_json::json!({"INVERT":true})),
        ("assertions", serde_json::json!([])),
        ("assertions", serde_json::json!(["design.Top.assert[0]"])),
        (
            "assertions",
            serde_json::json!(["property.claim", "property.hidden"]),
        ),
    ] {
        let mut changed = message.clone();
        changed[field] = invalid;
        assert!(matches!(run(&changed), Err(Error::Protocol(_))), "{field}");
    }
    Ok(())
}
