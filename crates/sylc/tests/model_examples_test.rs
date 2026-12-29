#[path = "support/simulation_dir_test.rs"]
mod simulation_dir;
use simulation_dir::{SimulationDir, run, tool_available};
use std::{fs, path::Path, process::Command};

fn fixtures() -> SimulationDir {
    let dir = SimulationDir::new("model-examples");
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/models");
    for name in [
        "register.syl",
        "stimulus.json",
        "register.py",
        "vendor_register.sv",
        "register_bridge.sv",
        "icarus.py",
    ] {
        fs::copy(src.join(name), dir.0.join(name)).unwrap();
    }
    dir
}

fn simulation(dir: &SimulationDir, model: Option<&str>) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_sylc"));
    command.current_dir(&dir.0).env("TMPDIR", &dir.0).args([
        "sim",
        "register.syl",
        "--stimulus",
        "stimulus.json",
        "--reference-model",
        "register.py",
        "--vcd",
        "trace.vcd",
        "--diagnostics-format",
        "json",
    ]);
    if let Some(model) = model {
        command.args([
            "--top",
            "MixedSwap",
            "--extern-model",
            &format!("MixedSwap.ip={model}"),
        ]);
    } else {
        command.args(["--top", "Swap"]);
    }
    command
}

fn check_trace(dir: &SimulationDir, model: Option<&str>) {
    let output = run(&mut simulation(dir, model), "register model trace");
    let name = if model.is_some() { "MixedSwap" } else { "Swap" };
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        format!("reference samples=19\n{name} cycles=6\nq=10100101\n")
    );
    let wave = fs::read_to_string(dir.0.join("trace.vcd")).unwrap();
    assert!(wave.contains("b001101xz "));
    assert!(wave.contains("#18\n"));
    if model.is_some() {
        assert!(wave.contains("$scope module ip $end"));
    }
}

#[test]
fn python_reference_matches_native_and_external_registers() {
    let dir = fixtures();
    check_trace(&dir, None);
    check_trace(&dir, Some("register.py"));
}

#[test]
fn icarus_register_agrees_with_reference_until_an_rtl_bug_is_introduced() {
    if !tool_available("iverilog") || !tool_available("vvp") {
        eprintln!("Skipping mixed RTL test because Icarus Verilog is unavailable");
        return;
    }
    let dir = fixtures();
    check_trace(&dir, Some("icarus.py"));
    let ip = dir.0.join("vendor_register.sv");
    let fault = fs::read_to_string(&ip)
        .unwrap()
        .replace("q <= d;", "q <= ~d;");
    fs::write(ip, fault).unwrap();
    let output = simulation(&dir, Some("icarus.py")).output().unwrap();
    assert_eq!(output.status.code(), Some(1));
    let report: serde_json::Value = serde_json::from_slice(&output.stderr).unwrap();
    let failure = &report["diagnostics"][0];
    assert_eq!(failure["code"], "E_SIM");
    assert_eq!(
        failure["message"],
        "step 1, rising (cycle 2, sample 4): reference mismatch at MixedSwap.q: expected 00100001, observed 11011110"
    );
    assert_eq!(failure["location"]["file"], "register.syl");
}
