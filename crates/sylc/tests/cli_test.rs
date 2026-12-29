#[path = "support/installed_test.rs"]
mod installed_test;

use std::process::Command;

#[test]
fn cli_help_flag_prints_usage() {
    let output = Command::new(env!("CARGO_BIN_EXE_sylc"))
        .arg("--help")
        .output()
        .expect("test must execute sylc --help");

    assert!(
        output.status.success(),
        "sylc --help failed\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );

    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("Usage:"));
    assert!(stdout.contains("--std-root"));
    assert!(stdout.contains("--out"));
}

#[test]
fn cli_version_flag_prints_crate_version() {
    let output = Command::new(env!("CARGO_BIN_EXE_sylc"))
        .arg("--version")
        .output()
        .expect("test must execute sylc --version");

    assert!(
        output.status.success(),
        "sylc --version failed\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );

    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains(env!("CARGO_PKG_VERSION")));
    assert!(stdout.contains("sylc"));
}

use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Output,
    sync::atomic::{AtomicU64, Ordering},
};

struct TestProject(PathBuf);
impl TestProject {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "syl-cli-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&path).unwrap();
        Self(path.canonicalize().unwrap())
    }
    fn write(&self, path: &str, text: &str) -> PathBuf {
        let path = self.0.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, text).unwrap();
        path
    }
    fn run(&self, cwd: &str, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_sylc"))
            .current_dir(self.0.join(cwd))
            .args(args)
            .output()
            .unwrap()
    }
}
impl Drop for TestProject {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn success(output: &Output) {
    assert!(
        output.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}
fn failure(output: &Output) {
    assert_eq!(
        output.status.code(),
        Some(1),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.stdout.is_empty());
}
fn report(output: &Output) -> Value {
    serde_json::from_slice(&output.stderr).expect("stderr must contain exactly one JSON report")
}

const CLEAN: &str = "cell Top(a: in Bit, y: out Bit) { y := a }\n";
const DUPLICATE: &str = "cell Top(y: out Bit) {\n    y := 0\n    y := 1\n}\n";

fn lint_filelist(dir: &Path, list: &str) {
    match Command::new("verilator")
        .current_dir(dir)
        .args(["--lint-only", "--sv", "-f", list])
        .output()
    {
        Ok(output) => success(&output),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            eprintln!("verilator unavailable")
        }
        Err(err) => panic!("{err}"),
    }
}

#[path = "cli_test/project_test.rs"]
mod project_test;

#[path = "cli_test/instance_test.rs"]
mod instance_test;

#[path = "cli_test/instance_binding_test.rs"]
mod instance_binding_test;

#[path = "cli_test/ip_discovery_test.rs"]
mod ip_discovery_test;

#[path = "cli_test/filelist_test.rs"]
mod filelist_test;

#[path = "cli_test/simulation_test.rs"]
mod simulation_test;

#[path = "cli_test/trace_test.rs"]
mod trace_test;

#[path = "cli_test/trace_links_test.rs"]
mod trace_links_test;

#[path = "cli_test/trace_rtl_test.rs"]
mod trace_rtl_test;

#[path = "cli_test/vcd_inputs_test.rs"]
mod vcd_inputs_test;

#[path = "cli_test/sim_backends_test.rs"]
mod sim_backends_test;

#[path = "cli_test/batch_steps_test.rs"]
mod batch_steps_test;

#[path = "cli_test/strict_assertion_test.rs"]
mod strict_assertion_test;

#[cfg(unix)]
#[path = "cli_test/cuda_cache_test.rs"]
mod cuda_cache_test;

#[path = "cli_test/checked_hardware_test.rs"]
mod checked_hardware_test;

#[path = "cli_test/format_test.rs"]
mod format_test;

#[path = "cli_test/static_guards_test.rs"]
mod static_guards_test;

#[path = "cli_test/memory_image_test.rs"]
mod memory_image_test;

#[path = "cli_test/models_test.rs"]
mod models_test;

#[path = "cli_test/stimulus_test.rs"]
mod stimulus_test;

#[path = "cli_test/workflow_test.rs"]
mod workflow_test;

#[path = "cli_test/dispatch_test.rs"]
mod dispatch_test;

#[path = "cli_test/output_test.rs"]
mod output_test;

#[path = "cli_test/emit_top_test.rs"]
mod emit_top_test;

#[path = "cli_test/source_map_test.rs"]
mod source_map_test;

#[path = "cli_test/build_test.rs"]
mod build_test;

#[path = "cli_test/synth_test.rs"]
mod synth_test;

#[path = "cli_test/board_test.rs"]
mod board_test;

#[path = "cli_test/binding_test.rs"]
mod binding_test;

#[path = "cli_test/build_image_test.rs"]
mod build_image_test;

#[path = "cli_test/plan_test.rs"]
mod plan_test;

#[path = "cli_test/case_test.rs"]
mod case_test;

#[path = "cli_test/deps_test.rs"]
mod deps_test;

#[path = "cli_test/deps_git_test.rs"]
mod deps_git_test;

#[path = "cli_test/capabilities_test.rs"]
mod capabilities_test;

#[path = "cli_test/explain_test.rs"]
mod explain_test;

#[path = "cli_test/agent_example_test.rs"]
mod agent_example_test;

#[path = "cli_test/resource_test.rs"]
mod resource_test;
