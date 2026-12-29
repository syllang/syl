use super::*;
use crate::{AnalysisHost, DocumentVersion, ProjectConfig};
use serde_json::json;
use std::fs;

const SOURCE: &str =
    "// 🔌 → α\r\ncell Top(x: in Bit, y: out Bit) {\r\n\ty := not x\r\n\ty := not x\r\n}\r\n";

fn host() -> AnalysisHost {
    AnalysisHost::with_config(ProjectConfig::new().with_no_std(true))
}

#[test]
fn exact_byte_and_utf16_ranges_survive_crlf_and_an_editor_version_change() {
    let tmp = tempfile::tempdir().unwrap();
    let src = tmp.path().join("top.syl");
    fs::write(&src, SOURCE).unwrap();
    let mut host = host();
    let disk = host.load(std::slice::from_ref(&src)).unwrap();
    let token = CancellationToken::new();
    let edit = disk
        .diagnostic_edit(&token)
        .unwrap()
        .unwrap_or_else(|| panic!("{:?} {:?}", disk.diagnostics(), disk.semantic_diagnostics()));
    let report = serde_json::to_value(&edit).unwrap();
    let start = SOURCE.rfind("\ty").unwrap();
    let line = "\ty := not x\r\n";
    assert_eq!(report["schema_version"], 1);
    assert_eq!(report["document_version"], 0);
    assert_eq!(report["kind"], "remove_duplicate_output_drive");
    assert_eq!(report["code"], CODE);
    assert_eq!(report["uri"], disk.files()[0].uri_str());
    assert_eq!(report["module"], json!(["top", "Top"]));
    assert_eq!(report["output"], "y");
    assert_eq!(report["expected_text"], line);
    assert_eq!(report["new_text"], "");
    assert_eq!(
        report["source_sha256"],
        format!("{:x}", Sha256::digest(SOURCE))
    );
    assert_eq!(
        report["edited_sha256"],
        format!("{:x}", Sha256::digest(edit.preview()))
    );
    assert_eq!(
        report["workspace_sha256"],
        disk.content_digest(&token).unwrap()
    );
    assert_eq!(report["previous"]["byte_start"], start - line.len() + 1);
    assert_eq!(report["primary"]["byte_start"], start + 1);
    assert_eq!(
        report["primary"]["range"]["start"],
        json!({"line":3,"character":1})
    );
    assert_eq!(
        report["remove"],
        json!({
            "byte_start": start,
            "byte_end": start + line.len(),
            "range": {"start":{"line":3,"character":0}, "end":{"line":4,"character":0}}
        })
    );
    assert_eq!(edit.preview(), SOURCE.replacen(line, "", 1));
    let uri = DocumentUri::from_file_path(&src);
    host.open_document(uri.clone(), SOURCE.into(), DocumentVersion::new(42));
    let overlay = host.snapshot().unwrap();
    let mut newer =
        serde_json::to_value(overlay.diagnostic_edit(&token).unwrap().unwrap()).unwrap();
    assert_eq!(newer["document_version"], 42);
    newer["document_version"] = json!(0);
    assert_eq!(newer, report);
    host.update_document(&uri, edit.preview().to_owned())
        .unwrap();
    let staged = host.snapshot().unwrap();
    assert!(staged.diagnostic_edit(&token).unwrap().is_none());
    assert!(staged.semantic_diagnostics().is_empty());
    assert!(staged.hwir().is_some());
    assert_eq!(fs::read_to_string(&src).unwrap(), SOURCE);
    assert_eq!(
        serde_json::to_value(disk.diagnostic_edit(&token).unwrap()).unwrap(),
        report
    );
    token.cancel();
    assert!(matches!(
        disk.diagnostic_edit(&token),
        Err(ProjectError::Cancelled)
    ));
}

#[test]
fn competing_drives_comments_nested_code_and_other_diagnostics_abstain() {
    let tmp = tempfile::tempdir().unwrap();
    let src = tmp.path().join("top.syl");
    for body in [
        "y := x\ny := not x",
        "y := x\n// preserve why\ny := x",
        "y := x\ny := x // retain",
        "y := x\ny := x\ny := x",
        "y := x y := x",
        "y := x\ny := x\nwrong := x",
        "y := x\n\ny := x",
        "y := x\ny := x\n}",
        "if true {\ny := x\ny := x\n}",
    ] {
        let text = format!("cell Top(x: in Bit, y: out Bit) {{\n{body}\n}}\n");
        fs::write(&src, &text).unwrap();
        let snapshot = host().load(std::slice::from_ref(&src)).unwrap();
        assert!(
            snapshot
                .diagnostic_edit(&CancellationToken::new())
                .unwrap()
                .is_none(),
            "{body}"
        );
        assert_eq!(fs::read_to_string(&src).unwrap(), text);
    }
}

#[test]
fn a_diagnostic_on_part_of_a_bus_or_an_internal_net_is_not_a_whole_output() {
    let tmp = tempfile::tempdir().unwrap();
    let src = tmp.path().join("top.syl");
    for text in [
        "cell Top(y: out UInt<2>) {\ny[0] := 1\ny[0] := 1\ny[1] := 0\n}\n",
        "cell Top(y: out Bit) {\nsignal z1: Bit\nz1 := 1\nz1 := 1\ny := z1\n}\n",
    ] {
        fs::write(&src, text).unwrap();
        let snapshot = host().load(std::slice::from_ref(&src)).unwrap();
        let issues = snapshot.semantic_diagnostics();
        assert_eq!(issues.len(), 1, "{issues:?}");
        assert_eq!(issues[0].code.as_deref(), Some(CODE), "{issues:?}");
        assert!(
            snapshot
                .diagnostic_edit(&CancellationToken::new())
                .unwrap()
                .is_none()
        );
    }
}
