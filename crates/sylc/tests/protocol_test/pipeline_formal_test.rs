use super::*;

#[test]
fn stage_contract_proves_covers_and_rejects_cancelled_input_acceptance() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let work = SimulationDir::new("stage_formal");
    run(
        Command::new(env!("CARGO_BIN_EXE_sylc"))
            .current_dir(&work.0)
            .args(["emit", "--std-root"])
            .arg(root.join("../../examples/std"))
            .arg(root.join("tests/protocol_test/pipeline_test.syl"))
            .args(["--out", "design_test.sv"]),
        "emit checked stage",
    );
    let sv = fs::read_to_string(work.0.join("design_test.sv")).unwrap();
    let module = sv
        .split_once("module StageLinkContract ")
        .unwrap()
        .1
        .split_once("endmodule")
        .unwrap()
        .0;
    assert!(
        module.contains("`ifdef FORMAL") && module.contains("assert ("),
        "{module}"
    );

    for tool in ["sby", "yosys", "yices-smt2"] {
        if !tool_available(tool) {
            eprintln!("SKIP stage proof, {tool} is missing");
            return;
        }
    }
    for name in ["pipeline_formal_test.sv", "pipeline_formal_test.sby"] {
        fs::copy(
            root.join("tests/protocol_test").join(name),
            work.0.join(name),
        )
        .unwrap();
    }
    for (task, exit, expected) in [
        ("prove", 0, "PASS"),
        ("cover", 0, "PASS"),
        ("mutant", 2, "FAIL"),
    ] {
        let output = Command::new("sby")
            .current_dir(&work.0)
            .args(["-d", task, "pipeline_formal_test.sby", task])
            .output()
            .unwrap();
        let log = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(output.status.code(), Some(exit), "{log}");
        let status = fs::read_to_string(work.0.join(task).join("status")).unwrap();
        assert_eq!(status.split_whitespace().next(), Some(expected), "{log}");
        if task == "mutant" {
            assert!(
                log.contains("StageLinkContract")
                    && work.0.join("mutant/engine_0/trace.vcd").is_file(),
                "{log}"
            );
        }
    }
}
