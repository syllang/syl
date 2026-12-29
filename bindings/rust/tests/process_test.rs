//! Isolate wire-level failures without requiring a solver or modifying sylc.
#![cfg(unix)]

use std::{fs, os::unix::fs::PermissionsExt, time::Duration};
use syltest::{Design, Error, Result};

fn script(body: &str) -> (tempfile::TempDir, Design) {
    let scratch = tempfile::tempdir().unwrap();
    let path = scratch.path().join("compiler_test.sh");
    fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
    (scratch, Design::new("test.syl", "Top").sylc(path))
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
    let (_tmp, design) = serve("read -r line\nexec sleep 10");
    let mut dut = design.simulator().timeout(Duration::from_secs(1)).open()?;
    assert!(matches!(dut.peek("x"), Err(Error::Timeout(_))));
    assert!(matches!(dut.peek("x"), Err(Error::Closed)));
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

#[test]
fn solver_error_is_distinct_from_a_failed_assertion() -> Result<()> {
    let message = serde_json::json!({
        "schema_version":1,"top":"Top","status":"missing_tool","mode":"prove",
        "message":"solver is missing","depth":16,"out_dir":"unavailable"
    });
    let (_tmp, design) = script(&format!("echo '{message}'\nexit 1"));
    let report = design.formal().prove()?;
    report.require(syltest::formal::Status::MissingTool)?;
    assert!(report.counterexample().is_err());
    Ok(())
}

#[test]
fn nonzero_exit_cannot_be_claimed_as_a_proof() {
    let message = serde_json::json!({
        "schema_version":1,"top":"Top","status":"proved","mode":"prove",
        "message":"spurious proof","depth":16,"out_dir":"unavailable"
    });
    let (_tmp, design) = script(&format!("echo '{message}'\nexit 1"));
    assert!(matches!(design.formal().prove(), Err(Error::Protocol(_))));
    let (_tmp, design) = script(&format!("echo '{message}'\nexit 0"));
    assert!(matches!(design.formal().bmc(), Err(Error::Protocol(_))));
}

#[test]
fn inconsistent_memory_metadata_ends_the_session() -> Result<()> {
    let sample = serde_json::json!({
        "ok":true, "cycle":0, "step":1, "path":"Top.words", "depth":4,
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
        let (_tmp, design) = serve(&format!(
            r#"read -r line
echo '{{"ok":true,"cycle":0,"step":1,"values":{{}}}}'
read -r line
echo '{reply}'"#
        ));
        let mut dut = design.sim()?;
        assert!(
            matches!(dut.memory("words", 0), Err(Error::Protocol(_))),
            "{field}"
        );
        assert!(!dut.is_open());
    }
    Ok(())
}
