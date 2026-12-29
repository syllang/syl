#[path = "support/packed_test.rs"]
mod packed;

use serde_json::json;

const DUPLICATE: &str = "E_MIDDLE_DUPLICATE_HARDWARE_DRIVER";

#[test]
fn different_iterations_can_take_opposite_branches_at_the_same_destination() {
    let shifted = r#"
bundle Pair { x: Bit y: Bit }
cell Top<N: nat = 2>(q: inout [N+1] Pair) {
    for i in 0..N {
        if COND { q[i+1].x := 0 }
        else { q[i].x := 1 }
    }
}
"#;
    // Iterations 0 and 1 both write q[1].x. Inout permits undriven lanes,
    // so completeness checks alone cannot catch this conflict.
    for test in [
        "i < 1",
        "1 > i",
        "i <= 0",
        "0 >= i",
        "i == 0",
        "i * 2 == 0",
        "i == 0 && i < N",
        "i + 1 == 1",
    ] {
        let source = shifted.replace("COND", test);
        packed::reject(&source, "duplicate hardware driver for q[*].x");
        packed::reject(
            &source.replace("[N+1] Pair", "[N+1] Bit").replace(".x", ""),
            DUPLICATE,
        );
    }
    packed::reject(&shifted.replace("COND", "i < 1"), "previous driver claim");
}

#[test]
fn a_transpose_can_alias_across_rows_even_for_a_compound_condition() {
    let transposed = r#"
bundle Pair { x: Bit y: Bit }
cell Top<N: nat = 3>(q: inout [N][N] Pair) {
    for i in 0..N { for j in 0..N {
        if COND { q[i][j].x := 0 }
        else { q[j][i].x := 1 }
        q[i][j].y := 1
    } }
}
"#;
    for test in ["i < 1", "j > 0", "i * 2 == 0", "i == 0 && j < N"] {
        let source = transposed.replace("COND", test);
        packed::reject(&source, "duplicate hardware driver for q[*][*].x");
        let output = source.replace("inout", "out");
        packed::reject(&output, DUPLICATE);
        packed::reject(&output, "E_MIDDLE_UNDRIVEN_OUT");
    }
}

#[test]
fn disjoint_shifted_ranges_and_loop_invariant_branches_remain_legal() {
    packed::verify(
        r#"
bundle Pair { x: Bit y: Bit }
cell Top<N: nat = 2, Gate: bool = true>(q: inout [N+1] Pair) {
    for i in 0..N {
        if i < 1 { q[i].x := 0 } else { q[i+1].x := 1 }
        if Gate && N > 1 { q[i+1].y := 0 } else { q[i].y := 1 }
    }
}
"#,
        &[json!({"drive":{"q":"zzzzzz"},"expect":{"q":"10z00z"}})],
        r#"module bench;
        tri [5:0] q, other;
        Top dut(.q(q));
        Top #(.Gate(1'b0)) off(.q(other));
        initial begin
            #1;
            if (q !== 6'b10z00z || other !== 6'b1zz101) $fatal(1,"wrong lanes");
        end
        endmodule"#,
    );
}

#[test]
fn only_axes_used_by_the_condition_must_match_at_an_alias() {
    packed::verify(
        r#"
cell Top<N: nat = 2>(q: out [N][N][N] Bit) {
    for i in 0..N { for j in 0..N { for k in 0..N {
        if i * 2 == 0 { q[i][j][k] := 1 }
        else { q[i][k][j] := 0 }
    } } }
}
"#,
        &[json!({"expect":{"q":15}})],
        r#"module bench;
        wire [7:0] q;
        Top dut(.*);
        initial begin #1; if (q !== 8'h0f) $fatal(1,"wrong plane"); end
        endmodule"#,
    );
}

#[test]
fn iterations_enclosing_a_declaration_have_distinct_local_drivers() {
    packed::verify(
        r#"
bundle Pair { x: Bit y: Bit }
cell Top<N: nat = 2>(q: out [N] Pair) {
    for i in 0..N {
        signal temp: Bit
        signal local_pair: Pair
        if i * 2 == 0 { temp := 1 local_pair.x := 0 }
        else { temp := 0 local_pair.x := 1 }
        local_pair.y := temp
        q[i] := local_pair
    }
}
"#,
        &[json!({"expect":{"q":9}})],
        r#"module bench;
        wire [3:0] q;
        Top dut(.*);
        initial begin #1; if (q !== 4'b1001) $fatal(1,"wrong local pair"); end
        endmodule"#,
    );
}

#[test]
fn independent_ordered_guards_cover_only_complementary_intervals() {
    let split = r#"
bundle Pair { x: Bit y: Bit }
cell Top<N: nat = 4>(q: out [N] Pair) {
    for i in 0..N {
        if 1 >= i { q[i].x := 1 }
        if not (i < 2) { q[i].y := 1 } else { q[i].y := 0 }
    }
    for j in 0..N { if j > 1 { q[j].x := 0 } }
}
"#;
    packed::verify(
        split,
        &[json!({"expect":{"q":90}})],
        r#"module bench;
        wire [7:0] q;
        Top dut(.*);
        initial begin #1; if (q !== 8'h5a) $fatal(1,"wrong split"); end
        endmodule"#,
    );
    packed::reject(&split.replace("j > 1", "j >= 1"), DUPLICATE);
    packed::reject(&split.replace("j > 1", "j > 2"), "out q[2].x is not driven");
}
