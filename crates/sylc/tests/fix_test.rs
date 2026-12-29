use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    fs,
    io::Write,
    path::Path,
    process::{Command, Output, Stdio},
};

const TOP: &str = "src/top.syl";
const SOURCE: &str = "// 🔌 → bêta\r\ncell Top(x: in Bit, y: out Bit, q: out Bit) {\r\n\ty := not x\r\n\ty := not x\r\n\tq := x\r\n}\r\n";
const OTHER: &str = "cell Other(x: in Bit, y: out Bit) { y := not x }\n";
const PLAN: &str = r#"{"schema_version":1,"top":"Top","steps":[{"drive":{"x":0},"expect":{"y":1}},{"drive":{"x":1},"expect":{"y":0}}]}"#;
const VERIFY: &[&str] = &["--verify", "edit.json", "--plan", "plan.json"];

fn project() -> tempfile::TempDir {
    let temp = tempfile::Builder::new().prefix("syl é ").tempdir().unwrap();
    let root = temp.path();
    fs::create_dir(root.join("src")).unwrap();
    fs::write(root.join("syl.toml"), "[paths]\nworkspace_roots=['src']\n").unwrap();
    fs::write(root.join(TOP), SOURCE).unwrap();
    fs::write(root.join("src/other.syl"), OTHER).unwrap();
    fs::write(root.join("plan.json"), PLAN).unwrap();
    temp
}

fn command(root: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_sylc"));
    cmd.current_dir(root)
        .args(["fix", "--json", "--diagnostics-format=json"]);
    cmd
}

fn result(output: Output) -> Value {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let diagnostics: Value = serde_json::from_slice(&output.stderr).unwrap();
    assert_eq!(diagnostics, json!({"schema_version": 1, "diagnostics":[]}));
    serde_json::from_slice(&output.stdout).unwrap()
}

fn preview(root: &Path) -> Value {
    let output = command(root).output().unwrap();
    fs::write(root.join("edit.json"), &output.stdout).unwrap();
    result(output)
}

fn fails(root: &Path, args: &[&str], code: &str) -> Value {
    let output = command(root).args(args).output().unwrap();
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(output.stdout.is_empty());
    let report: Value = serde_json::from_slice(&output.stderr).unwrap();
    assert_eq!(
        report["diagnostics"].as_array().unwrap().last().unwrap()["code"],
        code,
        "{report}"
    );
    report
}

fn contract(value: &Value, fields: &Value) {
    let actual: BTreeSet<_> = value
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    let names: BTreeSet<_> = fields
        .as_array()
        .unwrap()
        .iter()
        .map(|field| field.as_str().unwrap())
        .collect();
    assert_eq!(actual, names);
}

#[test]
fn preview_and_verification_agree_with_capabilities_without_writing_files() {
    let temp = project();
    let root = temp.path();
    let caps: Value = serde_json::from_slice(
        &Command::new(env!("CARGO_BIN_EXE_sylc"))
            .args(["capabilities", "--json"])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    let fix = caps["commands"]
        .as_array()
        .unwrap()
        .iter()
        .find(|cmd| cmd["name"] == "fix")
        .unwrap();
    let spec = fix["outputs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|out| out["format"] == "json")
        .unwrap();
    assert_eq!(spec["writes_sources"], false);
    assert_eq!(spec["verify_input"]["max_bytes"], 128 * 1024);
    assert_eq!(
        spec["plan_input"]["max_bytes"],
        syl_sim::bench::MAX_PLAN_BYTES
    );
    assert_eq!(fix["runtime_constraints"]["requires"]["--plan"], "--verify");
    let before = preview(root);
    assert_eq!(before, result(command(&root.join("src")).output().unwrap()));
    assert_eq!(before["schema_version"], 1);
    assert_eq!(before["status"], "candidate");
    assert!(before["verification"].is_null());
    contract(&before, &spec["fields"]);
    let edit = &before["candidate"];
    contract(edit, &spec["candidate_fields"]);
    for location in spec["locations"].as_array().unwrap() {
        contract(&edit[location.as_str().unwrap()], &spec["location_fields"]);
    }
    assert_eq!(edit["document_version"], 0);
    assert_eq!(edit["code"], "E_MIDDLE_DUPLICATE_HARDWARE_DRIVER");
    assert_eq!(spec["supported_diagnostics"], json!([edit["code"]]));
    assert_eq!(edit["kind"], "remove_duplicate_output_drive");
    assert_eq!(
        edit["source_sha256"],
        format!("{:x}", Sha256::digest(SOURCE))
    );
    assert_eq!(edit["remove"]["byte_start"], SOURCE.rfind("\ty").unwrap());
    assert_eq!(
        edit["remove"]["range"],
        json!({
            "start":{"line":3,"character":0},"end":{"line":4,"character":0}
        })
    );
    let after = result(command(root).args(VERIFY).output().unwrap());
    assert_eq!(after["candidate"], *edit);
    assert_eq!(after["status"], "verified");
    contract(&after["verification"], &spec["verification_fields"]);
    assert_eq!(
        after["verification"]["plan_sha256"],
        format!("{:x}", Sha256::digest(PLAN))
    );
    assert_eq!(after["verification"]["checks"], 2);
    assert_eq!(after["verification"]["observations"], 2);
    assert_eq!(after["verification"]["replay"], "pass");
    let mut child = command(root)
        .args(["--verify", "-", "--plan", "plan.json"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(serde_json::to_string_pretty(&before).unwrap().as_bytes())
        .unwrap();
    assert_eq!(after, result(child.wait_with_output().unwrap()));
    assert_eq!(fs::read(root.join(TOP)).unwrap(), SOURCE.as_bytes());
    assert_eq!(
        fs::read(root.join("src/other.syl")).unwrap(),
        OTHER.as_bytes()
    );
    assert_eq!(fs::read(root.join("plan.json")).unwrap(), PLAN.as_bytes());
    assert_eq!(fs::read_dir(root).unwrap().count(), 4);
    assert_eq!(fs::read_dir(root.join("src")).unwrap().count(), 2);
}

#[test]
fn reject_wrong_behavior_unrelated_top_and_unobserved_output() {
    let temp = project();
    let root = temp.path();
    preview(root);
    for (plan, code) in [
        (PLAN.replace("\"y\":1", "\"y\":0"), "E_TEST_EXPECT"),
        (PLAN.replace("Top", "Other"), "E_FIX_UNVERIFIED"),
        (
            json!({
                "schema_version":1,"top":"Top",
                "steps":[{"drive":{"x":"x"},"expect":{"y":"x"}}]
            })
            .to_string(),
            "E_FIX_UNVERIFIED",
        ),
        (
            json!({"schema_version":1,"top":"Top","steps":[{"drive":{"x":0}}]}).to_string(),
            "E_TEST_PLAN",
        ),
        (
            PLAN.replace("\"y\":1", "\"q\":0")
                .replace("\"y\":0", "\"q\":1"),
            "E_FIX_UNVERIFIED",
        ),
        ("{}".into(), "E_TEST_PLAN"),
    ] {
        fs::write(root.join("plan.json"), plan).unwrap();
        fails(root, VERIFY, code);
        assert_eq!(fs::read(root.join(TOP)).unwrap(), SOURCE.as_bytes());
    }
}

#[test]
fn bare_directory_reports_round_trip_and_oversized_candidates_are_never_offered() {
    let temp = project();
    let root = temp.path();
    fs::remove_file(root.join("syl.toml")).unwrap();
    let output = command(root).arg(".").output().unwrap();
    fs::write(root.join("edit.json"), &output.stdout).unwrap();
    let before = result(output);
    let after = result(command(root).args(VERIFY).arg(".").output().unwrap());
    assert_eq!(after["candidate"], before["candidate"]);
    assert_eq!(after["status"], "verified");
    let oversized = SOURCE.replace("Top", &"a".repeat(128 * 1024));
    fs::write(root.join(TOP), &oversized).unwrap();
    fails(root, &["."], "E_FIX_UNAVAILABLE");
    assert_eq!(fs::read(root.join(TOP)).unwrap(), oversized.as_bytes());
}

#[test]
fn reject_tampered_duplicate_missing_or_unknown_report_fields() {
    let temp = project();
    let root = temp.path();
    let report = preview(root).to_string();
    for invalid in [
        report.replace("\"new_text\":\"\"", "\"new_text\":\"x\""),
        report.replace("\"document_version\":0", "\"document_version\":1"),
        report.replace(
            "\"document_version\":0",
            "\"document_version\":1,\"document_version\":0",
        ),
        report.replace("\"candidate\":", "\"apply\":true,\"candidate\":"),
        report.replace("\"output\":\"y\",", ""),
        format!("{report}{{}}"),
    ] {
        assert_ne!(invalid, report);
        fs::write(root.join("edit.json"), invalid).unwrap();
        fails(root, VERIFY, "E_FIX_STALE");
    }
    fs::write(root.join("edit.json"), vec![b' '; 128 * 1024 + 1]).unwrap();
    fails(root, VERIFY, "E_IO");
    fails(root, &["--verify", "edit.json"], "E_CLI");
    fails(root, &["--plan", "plan.json"], "E_CLI");
    assert_eq!(fs::read(root.join(TOP)).unwrap(), SOURCE.as_bytes());
}

#[test]
fn stale_target_or_another_source_prevents_verification() {
    let temp = project();
    let root = temp.path();
    preview(root);
    fs::write(root.join("src/other.syl"), format!("{OTHER}// revised\n")).unwrap();
    fails(root, VERIFY, "E_FIX_STALE");
    fs::write(root.join("src/other.syl"), OTHER).unwrap();
    let revision = format!("// new revision\r\n{SOURCE}");
    fs::write(root.join(TOP), &revision).unwrap();
    fails(root, VERIFY, "E_FIX_STALE");
    assert_eq!(fs::read(root.join(TOP)).unwrap(), revision.as_bytes());
}

#[test]
fn conflicting_or_commented_drives_preserve_the_original_diagnostic() {
    let temp = project();
    let root = temp.path();
    for source in [
        SOURCE.replacen("not x", "x", 1),
        SOURCE.replacen("not x", "not x // keep", 1),
    ] {
        fs::write(root.join(TOP), &source).unwrap();
        let report = fails(root, &[], "E_FIX_UNAVAILABLE");
        assert_eq!(
            report["diagnostics"][0]["code"],
            "E_MIDDLE_DUPLICATE_HARDWARE_DRIVER"
        );
        assert_eq!(fs::read(root.join(TOP)).unwrap(), source.as_bytes());
    }
}

#[test]
fn protect_nonworkspace_inputs_and_package_sources() {
    let temp = project();
    let root = temp.path();
    fs::write(root.join("outside.syl"), SOURCE).unwrap();
    fails(root, &["outside.syl"], "E_FIX_PROTECTED");
    fails(root, &["--package-root", "src"], "E_FIX_PROTECTED");
    assert_eq!(
        fs::read(root.join("outside.syl")).unwrap(),
        SOURCE.as_bytes()
    );
}

#[cfg(unix)]
#[test]
fn refuse_readonly_hardlinked_and_symlinked_files_before_and_after_preview() {
    let temp = project();
    let root = temp.path();
    preview(root);
    let path = root.join(TOP);
    let link = root.join("alias.syl");
    std::os::unix::fs::symlink(&path, &link).unwrap();
    fails(root, &["alias.syl"], "E_FIX_PROTECTED");
    fs::remove_file(&link).unwrap();
    fs::hard_link(&path, &link).unwrap();
    fails(root, VERIFY, "E_FIX_PROTECTED");
    fs::remove_file(&link).unwrap();
    let mut permissions = fs::metadata(&path).unwrap().permissions();
    permissions.set_readonly(true);
    fs::set_permissions(&path, permissions).unwrap();
    fails(root, &[], "E_FIX_PROTECTED");
    assert_eq!(fs::read(&path).unwrap(), SOURCE.as_bytes());
}
