use super::{GENERATED, failure, report, request, run, workspace};
use serde_json::{Value, json};
use std::{fs, path::Path, process::Output};
use tempfile::tempdir;

pub(super) fn focused(output: &Output) -> Value {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let diagnostics: Value = serde_json::from_slice(&output.stderr).unwrap();
    assert_eq!(diagnostics, json!({"schema_version":1, "diagnostics":[]}));
    let value: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(value["schema_version"], 2);
    value
}

pub(super) fn wide_array(root: &Path) {
    fs::copy(
        workspace().join("examples/benchmarks/wide_alu_array.syl"),
        root.join("array.syl"),
    )
    .unwrap();
}

#[test]
fn focus_size_depends_on_ancestors_not_sibling_lanes() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    wide_array(root);
    let args = [
        "array.syl",
        "--no-std",
        "--top",
        "WideAluArray",
        "--signal",
        "lanes[3].acc",
        "--param",
    ];
    let mut sizes = Vec::new();
    for n in [4, 1024] {
        let param = format!("N={n}");
        let mut selected = args.to_vec();
        selected.push(&param);
        let full = report(&request(root, &selected));
        selected.push("--focus");
        let output = request(root, &selected);
        let data = focused(&output);
        assert!(
            output.stdout.len() <= 16 * 1024,
            "{} bytes",
            output.stdout.len()
        );
        sizes.push(output.stdout.len());
        assert_eq!(data["hierarchy_total"], n + 1);
        assert_eq!(data["hierarchy"].as_array().unwrap().len(), 2);
        assert_eq!(data["hierarchy"][0], full["hierarchy"][0]);
        assert_eq!(data["hierarchy"][1]["id"], "WideAluArray.lanes[3]");
        for key in [
            "top",
            "selected",
            "signals",
            "paths",
            "truncated",
            "cdc_edges",
        ] {
            assert_eq!(data[key], full[key], "{key}");
        }
        assert_eq!(data["signals"][0]["latency"]["reason"], "feedback");
        assert_eq!(data["signals"][0]["drivers"].as_array().unwrap().len(), 4);
        assert_eq!(data["signals"][0]["consumers"].as_array().unwrap().len(), 3);
        let schema: Value =
            serde_json::from_str(include_str!("../../../../api/inspect-v2.schema.json")).unwrap();
        for key in schema["required"].as_array().unwrap() {
            assert!(data.get(key.as_str().unwrap()).is_some(), "missing {key}");
        }
    }
    assert!(sizes[1].abs_diff(sizes[0]) < 1024, "{sizes:?}");
}

#[test]
fn focus_keeps_placement_and_inline_parents_and_real_truncation() {
    let dir = tempfile::Builder::new()
        .prefix("设计 #1 🔌 ")
        .tempdir()
        .unwrap();
    let root = dir.path();
    fs::write(root.join("design.syl"), GENERATED.replace('\n', "\r\n")).unwrap();
    let args = [
        "design.syl",
        "--top",
        "Top",
        "--signal",
        "gen_if_0.slots[1].sub.q",
        "--max-paths",
        "1",
        "--focus",
    ];
    let result = focused(&request(root, &args));
    assert_eq!(result["hierarchy_total"], 5);
    let ids = result["hierarchy"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["id"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(
        ids,
        ["Top", "Top.gen_if_0.slots[1]", "Top.gen_if_0.slots[1].sub"]
    );
    assert_eq!(result["truncated"], true);
    assert_eq!(result["paths"].as_array().unwrap().len(), 1);
    let original = report(&request(root, &args[..args.len() - 1]));
    assert_eq!(result["signals"], original["signals"]);
    assert_eq!(result["paths"], original["paths"]);
    let human = run(root, &args);
    assert!(human.status.success());
    let text = String::from_utf8(human.stdout).unwrap();
    assert!(
        text.lines()
            .nth(1)
            .unwrap()
            .contains("Top.gen_if_0.slots[1].sub.q")
    );
    assert!(text.contains("Instance chain (3 of 5)"));
    assert!(text.contains("Path enumeration truncated"));
    assert!(text.contains("Incident clock crossings (0 of 0)"));
    assert!(!text.contains("slots[0]"));
}

#[test]
fn focus_requires_a_real_selector_and_keeps_existing_error_codes() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    wide_array(root);
    let missing = run(root, &["array.syl", "--focus", "--json"]);
    assert_eq!(missing.status.code(), Some(2));
    assert!(missing.stdout.is_empty());
    assert!(
        String::from_utf8(missing.stderr)
            .unwrap()
            .contains("--signal")
    );
    let bad = failure(
        root,
        &[
            "array.syl",
            "--top",
            "WideAluArray",
            "--focus",
            "--signal",
            "missing",
        ],
    );
    assert_eq!(bad["code"], "E_INSPECT_SIGNAL");
    assert!(
        bad["message"]
            .as_str()
            .unwrap()
            .contains("--focus and --signal")
    );
}

#[test]
fn omitted_crossings_are_distinguishable_from_absent_crossings() {
    let data = focused(&request(
        &workspace(),
        &[
            "examples/std/cdc.syl",
            "--top",
            "PulseSynchronizer",
            "--focus",
            "--signal",
            "previous",
        ],
    ));
    assert_eq!(data["cdc_edges"], json!([]));
    assert_eq!(data["cdc_edges_total"], 2);
}

#[test]
fn capabilities_distinguish_focused_and_global_json_contracts() {
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_sylc"))
        .args(["capabilities", "--json"])
        .output()
        .unwrap();
    assert!(output.status.success());
    let catalog: Value = serde_json::from_slice(&output.stdout).unwrap();
    let command = catalog["commands"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "inspect")
        .unwrap();
    assert_eq!(command["requires"]["--focus"], "--signal");
    assert_eq!(command["requires"]["--page-size"], "--focus");
    assert_eq!(command["requires"]["--cursor"], "--page-size");
    let outputs = command["outputs"].as_array().unwrap();
    for (version, present) in [(1, json!(["--json"])), (2, json!(["--json", "--focus"]))] {
        let contract = outputs
            .iter()
            .find(|output| output["schema_version"] == version)
            .unwrap();
        assert_eq!(contract["when_present"], present);
        if version == 1 {
            assert_eq!(contract["when_absent"], json!(["--focus"]));
        }
        let schema: Value = serde_json::from_slice(
            &fs::read(workspace().join(contract["schema_path"].as_str().unwrap())).unwrap(),
        )
        .unwrap();
        assert_eq!(schema["required"], contract["fields"]);
        if version == 2 {
            assert_eq!(contract["max_page_size"], 256);
            assert_eq!(contract["optional_fields"], json!(["page"]));
            assert_eq!(
                contract["page_fields"],
                schema["properties"]["page"]["required"]
            );
        }
        assert_eq!(schema["properties"]["schema_version"]["const"], version);
    }
}
