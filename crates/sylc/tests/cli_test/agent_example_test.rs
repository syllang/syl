use super::*;

#[test]
fn offline_agent_checks_the_repair_without_editing_the_callers_project() {
    let caller = TestProject::new();
    let manifest = caller.write("syl.toml", "[");
    let source = caller.write("src/invert.syl", "untouched");
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/agent/diagnose.py");
    let python = if cfg!(windows) { "python" } else { "python3" };
    let output = Command::new(python)
        .current_dir(&caller.0)
        .env("TMPDIR", &caller.0)
        .env("TEMP", &caller.0)
        .env("TMP", &caller.0)
        .args(["-I", "-B"])
        .arg(script)
        .args(["--sylc", env!("CARGO_BIN_EXE_sylc")])
        .output()
        .expect("Python 3 is required to verify the offline agent example");
    success(&output);
    let log = String::from_utf8(output.stdout).unwrap();
    assert!(
        log.contains("E_MIDDLE_DUPLICATE_HARDWARE_DRIVER on line 4"),
        "{log}"
    );
    assert!(
        log.contains("Verified both inputs on the compiler overlay"),
        "{log}"
    );
    assert!(log.contains("TestInvert passed in 5 cycles"), "{log}");
    assert!(
        log.contains("Replayed both input values and verified Invert.y in Syl and RTL"),
        "{log}"
    );
    assert!(log.contains("bytes of SystemVerilog"), "{log}");
    assert_eq!(fs::read_to_string(source).unwrap(), "untouched");
    assert_eq!(fs::read_to_string(manifest).unwrap(), "[");
    assert!(!caller.0.join("design.sv").exists());
}

#[test]
fn offline_agent_preserves_unresolved_diagnostics_and_refuses_unsafe_edits() {
    let project = TestProject::new();
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let python = if cfg!(windows) { "python" } else { "python3" };
    let output = Command::new(python)
        .current_dir(&project.0)
        .args(["-I", "-B"])
        .arg(root.join("tests/cli_test/agent_example_test.py"))
        .arg(root.join("../../examples/agent/diagnose.py"))
        .arg(env!("CARGO_BIN_EXE_sylc"))
        .output()
        .expect("Python 3 is required to verify the offline agent example");
    success(&output);
}
