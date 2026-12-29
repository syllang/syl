use std::{fs, process::Command};

/// The native trace always runs. Replay that same trace against generated RTL
/// when Icarus is installed, and require the testbench to reach its end marker.
pub(super) fn replay(sv: &str, bench: &str) {
    if Command::new("iverilog")
        .arg("-V")
        .output()
        .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
    {
        eprintln!("Skipping RTL replay because iverilog is unavailable");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("design.sv"), sv).unwrap();
    fs::write(dir.path().join("bench.sv"), bench).unwrap();
    let compile = Command::new("iverilog")
        .args([
            "-g2012",
            "-s",
            "bench",
            "-o",
            "run",
            "design.sv",
            "bench.sv",
        ])
        .current_dir(dir.path())
        .output()
        .unwrap();
    assert!(compile.status.success(), "{compile:?}");
    let run = Command::new("vvp")
        .arg("run")
        .current_dir(dir.path())
        .output()
        .unwrap();
    assert!(
        run.status.success()
            && String::from_utf8_lossy(&run.stdout)
                .lines()
                .any(|line| line == "PASS"),
        "{run:?}"
    );
}
