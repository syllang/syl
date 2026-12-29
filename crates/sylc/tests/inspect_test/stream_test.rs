use super::{report, request, signal, workspace};
use std::{collections::BTreeSet, fs, path::Path, process::Command};
use syl_session::{AnalysisHost, CancellationToken, ProjectConfig, hardware::HardwareIndex};
use syl_sim::SimDesign;
use syl_span::Span;
use tempfile::tempdir;

const STREAM: &str = r#"
use std.skid.SkidBuffer
use std.stream.Stream

cell Checked<D: Domain>(clk: in Clock<D>, rst: in Reset<D>, up: in Stream<UInt<8>>.sink,
    down_ready: in Bit, down_valid: out Bit, down_payload: out UInt<8>,
) {
    let buffered = place SkidBuffer<UInt<8>, D>(clk: clk, rst: rst, up: up)
    buffered.ready := down_ready
    down_valid := buffered.valid
    down_payload := buffered.payload
}
"#;

fn wave_paths(root: &Path) -> BTreeSet<String> {
    let output = Command::new(env!("CARGO_BIN_EXE_sylc"))
        .current_dir(root)
        .args([
            "sim",
            "checked_stream.syl",
            "--top",
            "Checked",
            "--backend",
            "cpu-ref",
            "--cycles",
            "3",
            "--vcd",
            "stream.vcd",
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let bytes = fs::read(root.join("stream.vcd")).unwrap();
    let wave = syl_sim::vcd::VcdReader::new(bytes.as_slice()).unwrap();
    wave.signals().keys().cloned().collect()
}

#[test]
fn returned_fields_and_internal_registers_have_distinct_native_wave_and_editor_paths() {
    for binding in ["= place", "= inplace"] {
        verify_paths(&STREAM.replace("= place", binding), "Checked.buffered");
    }
}

#[test]
fn nested_views_keep_a_single_parent_prefix_in_source_paths() {
    let wrapped = include_str!("nested_stream_test.syl");
    for binding in ["= place", "= inplace"] {
        verify_paths(
            &wrapped.replace("= place", binding),
            "Checked.wrapper.buffered",
        );
    }
}

fn verify_paths(source: &str, prefix: &str) {
    let dir = tempdir().unwrap();
    let root = dir.path();
    let file = root.join("checked_stream.syl");
    fs::write(&file, source).unwrap();
    let data = report(&request(root, &["checked_stream.syl", "--top", "Checked"]));
    let public = format!("{prefix}.valid");
    let local = format!("{prefix}.$local.valid");
    assert_eq!(signal(&data, &public)["kind"], "wire");
    assert_eq!(signal(&data, &local)["kind"], "register");
    assert_eq!(signal(&data, &format!("{prefix}.head"))["kind"], "register");
    let ids = data["signals"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["id"].as_str().unwrap().to_owned())
        .collect::<BTreeSet<_>>();
    assert_eq!(ids.len(), data["signals"].as_array().unwrap().len());
    assert_eq!(wave_paths(root), ids);
    for id in [public.as_str(), local.as_str()] {
        let selected = report(&request(
            root,
            &["checked_stream.syl", "--top", "Checked", "--signal", id],
        ));
        assert_eq!(selected["selected"], id);
        assert_eq!(signal(&selected, id), signal(&data, id));
    }
    let mut host = AnalysisHost::with_config(ProjectConfig::new().with_workspace_root(workspace()));
    let snapshot = host.load(&[file]).unwrap();
    let native =
        SimDesign::from_hwir(snapshot.hwir().unwrap(), "Checked", &Default::default()).unwrap();
    assert!(native.regs.iter().any(|reg| reg.source.path == local));
    for reg in &native.regs {
        assert_eq!(reg.source.path, native.signals[reg.signal.0].source.path);
    }
    let index =
        HardwareIndex::build(&snapshot, Some("Checked"), &CancellationToken::new()).unwrap();
    for (suffix, expr, expected) in [
        ("/checked_stream.syl", "buffered.valid", public),
        ("/skid.syl", "down.valid := valid", local),
    ] {
        let file = snapshot
            .files()
            .iter()
            .find(|f| f.uri_str().ends_with(suffix))
            .unwrap();
        let source = snapshot.source_map().file(file.source_id()).unwrap();
        let cursor = source.text().find(expr).unwrap() + expr.len() - 1;
        let span = Span::new_in(file.source_id(), cursor, cursor + 1);
        let position = source.utf16_range(span).unwrap().start;
        assert_eq!(index.signals_at(file.uri(), position), [expected]);
    }
}

#[test]
fn trace_cross_probes_the_stream_field_and_child_register_independently() {
    for binding in ["= place", "= inplace"] {
        verify_trace(binding);
    }
}

fn verify_trace(binding: &str) {
    let dir = tempdir().unwrap();
    let root = dir.path();
    fs::write(
        root.join("checked_stream.syl"),
        STREAM.replace("= place", binding),
    )
    .unwrap();
    fs::write(
        root.join("steps.json"),
        r#"[
      {"drive":{"rst":1,"up_valid":0,"up_payload":0,"down_ready":0},"clocks":["clk"]},
      {"drive":{"rst":0,"up_valid":1,"up_payload":85},"clocks":["clk"]},
      {"drive":{"up_valid":0,"down_ready":1},"clocks":["clk"]}
    ]"#,
    )
    .unwrap();
    let run = |action: &str, extra: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_sylc"))
            .current_dir(root)
            .args([action, "checked_stream.syl", "--top", "Checked"])
            .args(extra)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        out.stdout
    };
    run("sim", &["--stimulus", "steps.json", "--vcd", "stream.vcd"]);
    run("emit", &["--out", "rtl.sv", "--source-map", "map.json"]);
    let public = "Checked.buffered.valid";
    let local = "Checked.buffered.$local.valid";
    let bytes = run(
        "trace",
        &[
            "--vcd",
            "stream.vcd",
            "--source-map",
            "map.json",
            "--signal",
            public,
            "--signal",
            local,
            "--changes",
            "--json",
        ],
    );
    let data: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(data["vcd"]["provenance"]["status"], "verified");
    assert_eq!(data["vcd"]["unmapped"], 0);
    let signals = data["signals"].as_array().unwrap();
    assert_eq!(signals.len(), 2);
    assert_ne!(signals[0]["code"], signals[1]["code"]);
    assert_eq!(signals[0]["changes"], signals[1]["changes"]);
    assert_eq!(
        signals[0]["changes"][2],
        serde_json::json!({"time":"4","value":"1"})
    );
    let inspected = report(&request(root, &["checked_stream.syl", "--top", "Checked"]));
    let text = fs::read_to_string(root.join("rtl.sv")).unwrap();
    let local_scope = if binding == "= place" {
        "Checked.buffered_inst"
    } else {
        "Checked"
    };
    for (id, scope) in [(local, local_scope), (public, "Checked")] {
        let item = signals.iter().find(|s| s["path"] == id).unwrap();
        let source = &item["source"];
        let origin = &signal(&inspected, id)["source"];
        for field in ["uri", "byte_start", "byte_end", "range"] {
            assert_eq!(source[field], origin[field], "{id} {field}");
        }
        let rtl = &item["rtl"];
        let identifier = signal(&inspected, id)["physical_name"].as_str().unwrap();
        assert_eq!(rtl["path"], format!("{scope}.{identifier}"));
        let start = rtl["byte_start"].as_u64().unwrap() as usize;
        let end = rtl["byte_end"].as_u64().unwrap() as usize;
        assert_eq!(&text[start..end], identifier);
    }
}
