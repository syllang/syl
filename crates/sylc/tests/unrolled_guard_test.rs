//! Unrolling a concrete inner loop can make a generate arm unreachable
//! even when the outer loop index or a parameter remains symbolic.

#[path = "support/packed_test.rs"]
mod packed;

use packed::simulation_dir::SimulationDir;
use serde_json::{Value, json};
use std::{fs, process::Command};

const SELECT: &str = r#"
    cell Top<N:nat=3>(d:in Bit, q:inout [2] Bit) {
        for i in 0..N {
            for j in 0..4 {
                if i*2 == 4 && j*j == 1 { q[0] := d }
                if i*2 != 4 || j*j != 1 { } else { q[1] := not d }
            }
        }
    }
"#;

#[test]
fn only_the_active_inner_iteration_drives_the_bus() {
    packed::verify(
        SELECT,
        &[
            json!({"drive":{"d":0, "q":"zz"},"expect":{"q":2}}),
            json!({"drive":{"d":1, "q":"zz"},"expect":{"q":1}}),
        ],
        r#"module bench;
            reg d;
            tri [1:0] q, disabled;
            Top a(.d(d), .q(q));
            Top #(.N(2)) b(.d(d), .q(disabled));
            initial for (int i=0; i<2; i++) begin
                d = i[0]; #1;
                if (q !== {~d,d} || disabled !== 2'bzz)
                    $fatal(1, "bad generate selection for d=%b", d);
            end
        endmodule"#,
    );
    for overlapping in [
        SELECT.replace("j*j == 1", "j < 2"),
        SELECT.replace("j*j != 1", "j >= 2"),
    ] {
        packed::reject(&overlapping, "E_MIDDLE_DUPLICATE_HARDWARE_DRIVER");
    }
}

#[test]
fn decisive_right_operand_preserves_left_operand_failures() {
    let source = r#"
        cell Top<N:nat=0>(d:in Bit, q:out [2] Bit) {
            for j in 0..2 {
                if 1/N == 1 && j == 7 { q[j] := d }
                else { q[j] := not d }
            }
        }
    "#;
    let dir = SimulationDir::new("guard");
    fs::write(dir.0.join("design.syl"), source).unwrap();
    let simulate = |n: &str| {
        Command::new(env!("CARGO_BIN_EXE_sylc"))
            .current_dir(&dir.0)
            .args([
                "--diagnostics-format",
                "json",
                "sim",
                "design.syl",
                "--top",
                "Top",
                "--param",
                n,
                "--cycles",
                "0",
            ])
            .output()
            .unwrap()
    };
    let invalid = simulate("N=0");
    assert_eq!(invalid.status.code(), Some(1));
    let report: Value = serde_json::from_slice(&invalid.stderr).unwrap();
    let error = &report["diagnostics"][0];
    assert_eq!(error["code"], "E_SIM", "{report}");
    assert!(
        error["message"].as_str().unwrap().contains("Div 0"),
        "{report}"
    );
    let valid = simulate("N=1");
    assert!(valid.status.success(), "{valid:?}");
    assert!(
        String::from_utf8(valid.stdout)
            .unwrap()
            .lines()
            .any(|s| s == "q=11")
    );
    packed::reject(
        &source.replace("1/N", "1/0"),
        "E_MIDDLE_INVALID_CONST_BINARY",
    );
}
