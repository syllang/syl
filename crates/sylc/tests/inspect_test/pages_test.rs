use super::{
    failure,
    focus_test::{focused, wide_array},
    installed_test, report, request, run,
};
use serde_json::{Value, json};
use std::{fs, path::Path};
use tempfile::tempdir;

fn clock(root: &Path, cursor: Option<&str>) -> Value {
    let mut args = vec![
        "array.syl",
        "--no-std",
        "--top",
        "WideAluArray",
        "--param",
        "N=1024",
        "--signal",
        "clk",
        "--focus",
        "--max-depth",
        "1",
        "--max-paths",
        "1",
        "--page-size",
        "250",
    ];
    if let Some(cursor) = cursor {
        args.extend(["--cursor", cursor]);
    }
    focused(&request(root, &args))
}

#[test]
fn separate_cli_processes_reassemble_all_direct_consumers_exactly_once() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    wide_array(root);
    let args = [
        "array.syl",
        "--no-std",
        "--top",
        "WideAluArray",
        "--param",
        "N=1024",
        "--signal",
        "clk",
        "--max-depth",
        "1",
        "--max-paths",
        "1",
    ];
    let base = report(&request(root, &args));
    assert!(base.get("page").is_none());
    let full = &base["signals"][0]["consumers"];
    assert_eq!(full.as_array().unwrap().len(), 1024);
    let mut consumers = Vec::new();
    let mut cursor: Option<String> = None;
    let mut snapshot = Value::Null;
    for offset in (0..1024).step_by(250) {
        let partial = clock(root, cursor.as_deref());
        let page = &partial["page"];
        if snapshot.is_null() {
            snapshot = page["snapshot"].clone();
            assert!(!snapshot.as_str().unwrap().is_empty());
        }
        assert_eq!(page["snapshot"], snapshot);
        assert_eq!(page["offset"], offset);
        assert_eq!(page["total"], 1024);
        assert_eq!(page["drivers"], 0);
        assert_eq!(page["consumers"], 1024);
        assert_eq!(partial["truncated"], true);
        assert_eq!(partial["paths"], base["paths"]);
        let items = partial["signals"][0]["consumers"].as_array().unwrap();
        assert_eq!(items.len(), 250.min(1024 - offset));
        consumers.extend(items.iter().cloned());
        cursor = page["next"].as_str().map(String::from);
        assert_eq!(cursor.is_none(), consumers.len() == 1024);
    }
    assert_eq!(json!(consumers), *full);
}

#[test]
fn bundled_standard_library_paths_do_not_expire_the_next_cursor() {
    let dir = tempdir().unwrap();
    let installed = installed_test::Compiler::new(dir.path());
    fs::write(
        dir.path().join("design.syl"),
        "use std.cdc.TwoStageBitSync
        cell Top<D:Domain>(clk:in Clock<D>,rst:in Reset<D>,i:in Bit)->y:Bit {
            let sync = place TwoStageBitSync<D>(clk,rst,i)
            y:=sync
        }",
    )
    .unwrap();
    let args = [
        "inspect",
        "design.syl",
        "--top",
        "Top",
        "--signal",
        "sync.stage1",
        "--focus",
        "--page-size",
        "1",
        "--json",
        "--diagnostics-format=json",
    ];
    let first = focused(&installed.run(&args));
    let token = first["page"]["next"].as_str().unwrap();
    let mut continued = args.to_vec();
    continued.extend(["--cursor", token]);
    let next = focused(&installed.run(&continued));
    assert_eq!(first["page"]["snapshot"], next["page"]["snapshot"]);
    assert_eq!(next["page"]["offset"], 1);
    assert!(
        next["signals"][0]["source"]["uri"]
            .as_str()
            .unwrap()
            .starts_with("syl-std:///")
    );
}

#[test]
fn page_cursor_rejects_a_changed_source_selector_or_limit_without_stdout() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    wide_array(root);
    let args = [
        "array.syl",
        "--no-std",
        "--top",
        "WideAluArray",
        "--signal",
        "clk",
        "--focus",
        "--page-size",
        "1",
    ];
    let data = focused(&request(root, &args));
    let cursor = data["page"]["next"].as_str().unwrap();
    let mut continued = args.to_vec();
    continued.extend(["--cursor", cursor]);
    let human = run(root, &args);
    assert!(human.status.success());
    let text = String::from_utf8(human.stdout).unwrap();
    assert!(text.contains("dependencies 1 of 4, offset 0"));
    assert!(text.contains(&format!("--cursor {cursor}")));
    for (index, value) in [(5, "rst"), (8, "2")] {
        let mut changed = continued.clone();
        changed[index] = value;
        let error = failure(root, &changed);
        assert_eq!(error["code"], "E_INSPECT");
        assert!(
            error["message"]
                .as_str()
                .unwrap()
                .contains("Restart at the first page")
        );
    }
    let path = root.join("array.syl");
    let original = fs::read_to_string(&path).unwrap();
    fs::write(path, format!("{original}\n// changed")).unwrap();
    let stale = failure(root, &continued);
    assert_eq!(stale["code"], "E_INSPECT");
    assert!(stale["message"].as_str().unwrap().contains("expired"));
    let mut invalid = continued.clone();
    *invalid.last_mut().unwrap() = "invalid";
    assert!(
        failure(root, &invalid)["message"]
            .as_str()
            .unwrap()
            .contains("invalid inspection cursor")
    );
    for size in ["0", "257"] {
        let mut invalid = args;
        invalid[8] = size;
        assert_eq!(failure(root, &invalid)["code"], "E_INSPECT_LIMIT");
    }
}

#[test]
fn page_size_is_opt_in_and_requires_a_focused_signal() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    wide_array(root);
    let args = [
        "array.syl",
        "--no-std",
        "--top",
        "WideAluArray",
        "--signal",
        "clk",
        "--focus",
    ];
    let unpaged = focused(&request(root, &args));
    assert!(unpaged.get("page").is_none());
    for options in [
        &["array.syl", "--signal", "clk", "--page-size", "1"][..],
        &["array.syl", "--signal", "clk", "--focus", "--cursor", "x"],
        &["array.syl", "--page-size", "1", "--focus"],
    ] {
        let output = run(root, options);
        assert_eq!(output.status.code(), Some(2));
        assert!(output.stdout.is_empty());
    }
}
