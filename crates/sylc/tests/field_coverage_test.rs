#[path = "support/packed_test.rs"]
mod packed;

use serde_json::json;

const SHIFTED: &str = r#"
bundle Pair { x: Bit y: Bit }
cell Top<N: nat = 3>(d: in [N] Bit, q: out [N+2] Pair) {
    q[0] := Pair{x:0,y:1}
    q[1].x := 1
    q[1].y := 0
    for i in 0..N {
        q[i+2].x := d[i]
        if i == 0 { q[i+2].y := d[i] }
        else { q[i+2].y := not d[i] }
    }
}
"#;

#[test]
fn a_shifted_suffix_can_follow_whole_and_split_prefix_words() {
    packed::verify(
        SHIFTED,
        &[
            json!({"drive":{"d":5},"expect":{"q":633}}),
            json!({"drive":{"d":2},"expect":{"q":393}}),
        ],
        r#"module bench;
        bit [2:0] d;
        wire [9:0] q;
        Top dut(.*);
        initial begin
            for (int i=0; i<8; i++) begin
                d=i; #1;
                if (q !== {d[2],~d[2],d[1],~d[1],d[0],d[0],2'b10,2'b01})
                    $fatal(1,"wrong shifted lanes");
            end
        end
        endmodule"#,
    );
    packed::reject(
        &SHIFTED.replace("q[1].y := 0", ""),
        "out q[1].y is not driven",
    );
    packed::reject(
        &SHIFTED.replace("q[i+2].x", "q[i+1].x"),
        "duplicate hardware driver for q[1].x",
    );
    packed::reject(
        &SHIFTED.replace("q[i+2].x", "q[i+3].x"),
        "E_MIDDLE_DRIVER_PLACE_OUT_OF_BOUNDS",
    );
}

#[test]
fn a_field_can_be_covered_by_disjoint_subranges() {
    let source = r#"
bundle Word { hdr: Bit data: UInt<4> }
cell Top<N: nat = 2>(d: in [N] UInt<4>, q: out [N] Word) {
    for i in 0..N {
        q[i].hdr := d[i][0]
        q[i].data[3:2] := d[i][1:0]
        q[i].data[1:0] := d[i][3:2]
    }
}
"#;
    packed::verify(
        source,
        &[json!({"drive":{"d":167},"expect":{"q":349}})],
        r#"module bench;
        bit [7:0] d;
        wire [9:0] q;
        Top dut(.*);
        initial begin
            for (int i=0; i<256; i++) begin
                d=i; #1;
                if (q !== {d[4],d[5:4],d[7:6],d[0],d[1:0],d[3:2]})
                    $fatal(1,"wrong field slices");
            end
        end
        endmodule"#,
    );
    packed::reject(
        &source.replace("q[i].data[1:0] := d[i][3:2]", ""),
        "out q[*].data[0] is not driven",
    );
    packed::reject(
        &source.replace("data[1:0]", "data[2:1]"),
        "duplicate hardware driver for q[*].data[2:1]",
    );
}

#[test]
fn a_shared_default_width_or_loop_does_not_prove_matrix_coverage() {
    let source = r#"
bundle Pair { x: Bit y: Bit }
cell Top<N: nat = 2, M: nat = 2>(d: in [N] Bit, q: out [N][N] Pair) {
    for i in 0..N {
        for j in 0..N {
            q[i][j].x := d[i]
            q[j][i].y := d[j]
        }
    }
}
"#;
    // Both orientations reach every element. Each pair in row i is {d[i], d[i]}.
    packed::verify(
        source,
        &[json!({"drive":{"d":1},"expect":{"q":15}})],
        r#"module bench;
        bit [1:0] d;
        wire [7:0] q;
        Top dut(.*);
        initial begin
            d=1; #1;
            if (q !== 8'h0f) $fatal(1,"wrong matrix row");
            d=2; #1;
            if (q !== 8'hf0) $fatal(1,"wrong matrix row");
        end
        endmodule"#,
    );
    for invalid in [
        source.replace("q[j][i].y", "q[i][i].y"),
        source.replace("for j in 0..N", "for j in 0..M"),
        source.replace(
            "q[j][i].y := d[j]",
            "if i == 0 { q[i][j].y := 0 } else { q[j][i].y := 1 }",
        ),
    ] {
        packed::reject(&invalid, "E_MIDDLE_UNDRIVEN_OUT");
    }
}

#[test]
fn a_local_bank_cannot_use_its_own_replication_to_fill_missing_fields() {
    let source = r#"
bundle Pair { x: Bit y: Bit }
cell Top<N: nat = 3>(d: in [N] Bit, q: out [N][N] Pair) {
    for i in 0..N {
        signal bank: [N] Pair
        for j in 0..N {
            bank[j].x := d[i]
            bank[i].y := d[j]
        }
        q[i] := bank
    }
}
"#;
    packed::reject(source, "signal bank[*].y is not driven");
    packed::reject(source, "bank[*].y is read before it is fully driven");
    packed::reject(source, "field bank[*].y declared here");
}

#[test]
fn large_banks_are_checked_at_the_written_boundaries() {
    packed::reject(
        &SHIFTED
            .replace("nat = 3", "nat = 100000000")
            .replace("else { q[i+2].y := not d[i] }", ""),
        "out q[2].y is not driven",
    );
}

#[test]
fn a_valid_field_read_does_not_mask_an_adjacent_missing_field() {
    use packed::simulation_dir::SimulationDir;
    use std::{fs, process::Command};

    let work = SimulationDir::new("field_read_cache");
    for (expression, expected_reads) in [
        ("bank[i].x", 0),
        ("bank[i].x and bank[i].y", 1),
        ("bank[i].y and bank[i].x", 1),
    ] {
        let source = format!(
            r#"
bundle Pair {{ x: Bit y: Bit }}
cell Top<N: nat = 3>(d: in [N] Bit, q: out [N] Bit) {{
    signal bank: [N] Pair
    for i in 0..N {{
        bank[i].x := d[i]
        q[i] := {expression}
    }}
}}
"#
        );
        fs::write(work.0.join("bank_test.syl"), source).unwrap();
        let result = Command::new(env!("CARGO_BIN_EXE_sylc"))
            .current_dir(&work.0)
            .args(["--diagnostics-format", "json", "check", "bank_test.syl"])
            .output()
            .unwrap();
        assert!(!result.status.success());
        let report: serde_json::Value = serde_json::from_slice(&result.stderr).unwrap();
        let diagnostics = report["diagnostics"].as_array().unwrap();
        assert_eq!(diagnostics.len(), expected_reads + 1, "{report}");
        assert_eq!(
            diagnostics
                .iter()
                .filter(|d| d["code"] == "E_MIDDLE_UNDRIVEN_READ")
                .count(),
            expected_reads,
            "{report}"
        );
        assert!(
            diagnostics
                .iter()
                .all(|d| d["message"].as_str().unwrap().contains("bank[*].y")),
            "{report}"
        );
    }
}
