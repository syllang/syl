#[path = "support/packed_test.rs"]
mod packed;

use serde_json::json;

const CHOICES: &str = r#"
bundle Pair { x: Bit y: Bit }
cell Top<N: nat = 3, Gate: bool = true>(d: in [N] Bit, q: out [N] Pair) {
    if Gate { for i in 0..N { q[i].x := d[i] } }
    if not Gate { for j in 0..N { q[j].x := not d[j] } }
    for i in 0..N { if i == 0 { q[i].y := d[i] } }
    for j in 0..N { if 0 != j { q[j].y := not d[j] } }
}
"#;

#[test]
fn complementary_conditions_in_separate_loops_cover_every_lane() {
    packed::verify(
        CHOICES,
        &[
            json!({"drive":{"d":5},"expect":{"q":39}}),
            json!({"drive":{"d":2},"expect":{"q":24}}),
        ],
        r#"module bench;
        bit [2:0] d;
        wire [5:0] q, inverted;
        Top dut(.d(d),.q(q));
        Top #(.Gate(1'b0)) other(.d(d),.q(inverted));
        initial begin
            for (int i=0; i<8; i++) begin
                d=i; #1;
                if (q !== {d[2],~d[2],d[1],~d[1],d[0],d[0]}) $fatal(1,"wrong true arm");
                if (inverted !== (q ^ 6'b101010)) $fatal(1,"wrong false arm");
            end
        end
        endmodule"#,
    );
    for invalid in [
        CHOICES.replace("0 != j", "1 != j"),
        CHOICES
            .replace("Gate: bool = true", "Gate: bool = true, Other: bool = true")
            .replace("not Gate", "not Other"),
    ] {
        packed::reject(&invalid, "E_MIDDLE_DUPLICATE_HARDWARE_DRIVER");
        packed::reject(&invalid, "E_MIDDLE_UNDRIVEN_OUT");
    }
}

#[test]
fn a_guard_can_exclude_a_fixed_lane_but_must_exclude_the_right_one() {
    let source = r#"
bundle Pair { x: Bit y: Bit }
cell Top<N: nat = 3>(d: in [N+1] Bit, q: out [N+1] Pair) {
    q[0] := Pair {x:1,y:0}
    for i in 0..N+1 {
        if i != 0 {
            q[i].x := d[i]
            q[i].y := not d[i]
        }
    }
}
"#;
    packed::verify(
        source,
        &[json!({"drive":{"d":10},"expect":{"q":154}})],
        r#"module bench;
        bit [3:0] d;
        wire [7:0] q;
        Top dut(.*);
        initial begin
            for (int i=0; i<16; i++) begin
                d=i; #1;
                if (q !== {d[3],~d[3],d[2],~d[2],d[1],~d[1],2'b10})
                    $fatal(1,"wrong fixed lane");
            end
        end
        endmodule"#,
    );
    let wrong = source.replace("i != 0", "i != 1");
    packed::reject(&wrong, "duplicate hardware driver for q[0].x");
    packed::reject(&wrong, "out q[1].x is not driven");
}

#[test]
fn opposite_rows_and_columns_can_overlap_on_different_iterations() {
    let single = r#"
bundle Pair { x: Bit y: Bit }
cell Top<N: nat = 3>(d: in [N] Bit, q: out [N][N] Pair) {
    for i in 0..N {
        for j in 0..N {
            if i == 0 { q[i][j].x := d[i] }
            else { q[j][i].x := d[i] }
            q[i][j].y := d[j]
        }
    }
}
"#;
    // One source branch can also project its condition onto different
    // dimensions for different fields. The label alone is insufficient.
    let separate = r#"
bundle Pair { x: Bit y: Bit }
cell Top<N: nat = 3>(d: in [N] Bit, q: out [N][N] Pair) {
    for i in 0..N { for j in 0..N {
        if i == 0 { q[i][j].x := d[i] q[j][i].y := d[i] }
    } }
    for a in 0..N { for b in 0..N {
        if b != 0 { q[a][b].x := d[b] q[b][a].y := d[b] }
    } }
}
"#;
    for invalid in [single, separate] {
        packed::reject(invalid, "duplicate hardware driver for q[*][*].x");
    }
    packed::reject(single, "out q[1][0].x is not driven");
    // In the second example both fields have a hole. Row-major traversal
    // encounters the missing y in row zero before x in row one.
    packed::reject(separate, "duplicate hardware driver for q[*][*].y");
    packed::reject(separate, "out q[0][1].y is not driven");
}
