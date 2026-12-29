use super::{report, request, signal, workspace};
use std::{collections::BTreeSet, fs, path::Path, process::Command};
use syl_session::{AnalysisHost, CancellationToken, ProjectConfig, hardware::HardwareIndex};
use syl_sim::SimDesign;
use syl_span::SourcePosition;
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
    let wave = fs::read_to_string(root.join("stream.vcd")).unwrap();
    let mut names = BTreeSet::new();
    let mut scopes = Vec::new();
    for line in wave.lines() {
        let tokens = line.split_whitespace().collect::<Vec<_>>();
        match tokens.as_slice() {
            ["$scope", "module", name, "$end"] => scopes.push(*name),
            ["$upscope", "$end"] => {
                scopes.pop().unwrap();
            }
            ["$var", "wire", _, _, name, "$end"] => {
                let path = format!("{}.{name}", scopes.join("."));
                assert!(names.insert(path.clone()), "duplicate VCD path {path}");
            }
            ["$enddefinitions", "$end"] => break,
            _ => {}
        }
    }
    names
}

#[test]
fn returned_fields_and_internal_registers_have_distinct_native_wave_and_editor_paths() {
    for binding in ["= place", "= inplace"] {
        verify_paths(binding);
    }
}

fn verify_paths(binding: &str) {
    let dir = tempdir().unwrap();
    let root = dir.path();
    let file = root.join("checked_stream.syl");
    fs::write(&file, STREAM.replace("= place", binding)).unwrap();
    let data = report(&request(root, &["checked_stream.syl", "--top", "Checked"]));
    let public = "Checked.buffered.valid";
    let local = "Checked.buffered.$local.valid";
    assert_eq!(signal(&data, public)["kind"], "wire");
    assert_eq!(signal(&data, local)["kind"], "register");
    assert_eq!(signal(&data, "Checked.buffered.head")["kind"], "register");
    let ids = data["signals"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["id"].as_str().unwrap().to_owned())
        .collect::<BTreeSet<_>>();
    assert_eq!(ids.len(), data["signals"].as_array().unwrap().len());
    assert_eq!(wave_paths(root), ids);
    for id in [public, local] {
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
    let uri = |suffix: &str| {
        snapshot
            .files()
            .iter()
            .find(|f| f.uri_str().ends_with(suffix))
            .unwrap()
            .uri()
    };
    assert_eq!(
        index.signals_at(uri("/checked_stream.syl"), SourcePosition::new(9, 28)),
        [public]
    );
    assert_eq!(
        index.signals_at(uri("/skid.syl"), SourcePosition::new(11, 19)),
        [local]
    );
}
