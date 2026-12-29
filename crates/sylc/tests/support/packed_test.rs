use std::{fs, process::Command};

#[path = "simulation_dir_test.rs"]
pub(super) mod simulation_dir;
use simulation_dir::{SimulationDir, run, tool_available};

pub(super) fn verify(source: &str, stimulus: &[serde_json::Value], bench: &str) {
    let work = SimulationDir::new("packed_projection");
    fs::write(work.0.join("design.syl"), source).unwrap();
    fs::write(
        work.0.join("input.json"),
        serde_json::to_vec(stimulus).unwrap(),
    )
    .unwrap();
    let sylc = || {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_sylc"));
        cmd.current_dir(&work.0);
        cmd
    };
    run(
        sylc().args([
            "sim",
            "design.syl",
            "--top",
            "Top",
            "--stimulus",
            "input.json",
        ]),
        "simulate packed projections",
    );
    run(
        sylc().args(["emit", "design.syl", "--out", "design.sv"]),
        "emit packed projections",
    );
    if tool_available("verilator") {
        run(
            Command::new("verilator").current_dir(&work.0).args([
                "--lint-only",
                "--sv",
                "--top-module",
                "Top",
                "design.sv",
            ]),
            "check projection widths",
        );
    }
    if !tool_available("iverilog") {
        return;
    }
    fs::write(work.0.join("bench.sv"), bench).unwrap();
    run(
        Command::new("iverilog").current_dir(&work.0).args([
            "-g2012",
            "-s",
            "bench",
            "-o",
            "rtl",
            "design.sv",
            "bench.sv",
        ]),
        "compile packed projections",
    );
    run(
        Command::new("vvp").current_dir(&work.0).arg("rtl"),
        "run packed projections",
    );
}

pub(super) fn reject(source: &str, message: &str) {
    let work = SimulationDir::new("invalid_packed_projection");
    fs::write(work.0.join("design.syl"), source).unwrap();
    for args in [
        &["check", "design.syl"][..],
        &["emit", "design.syl", "--out", "design.sv"][..],
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_sylc"))
            .current_dir(&work.0)
            .args(args)
            .output()
            .unwrap();
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(
            !output.status.success() && error.contains(message),
            "{args:?}\n{source}\n{error}"
        );
        assert!(!work.0.join("design.sv").exists());
    }
}
