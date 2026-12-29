#[path = "support/packed_test.rs"]
mod packed;

use serde_json::json;

const DUPLICATE: &str = "E_MIDDLE_DUPLICATE_HARDWARE_DRIVER";

#[test]
fn shifted_tristate_enables_can_assert_together() {
    let shifted = r#"
cell Top<N: nat = 2>(e: in [N] Bit, q: inout [N+1] Bit) {
    for i in 0..N {
        if i < 1 {
            q[i+1] := select priority { e[i] => zero<Bit>(), default => z<Bit>() }
        } else {
            q[i] := select priority { not e[i] => not zero<Bit>(), default => z<Bit>() }
        }
    }
}
"#;
    // e=01 enables both the '0 from iteration 0 and the '1 from
    // iteration 1. Both drivers target q[1] even via a local wire.
    packed::reject(shifted, DUPLICATE);
    let local = shifted
        .replace("e[i]", "enable")
        .replace("if i < 1", "signal enable: Bit := e[i] if i < 1");
    packed::reject(&local, DUPLICATE);
}

#[test]
fn a_transposed_drive_uses_the_other_lanes_enable() {
    let source = r#"
cell Top<N: nat = 2>(e: in [N] Bit, f: in [N][N] Bit, q: inout [N][N] Bit) {
    for i in 0..N {
        signal outer: Bit := e[i]
        for j in 0..N {
            signal inner: Bit := f[i][j]
            q[i][j] := select priority { EN => zero<Bit>(), default => z<Bit>() }
            q[j][i] := select priority { not (EN) => not zero<Bit>(), default => z<Bit>() }
        }
    }
}
"#;
    for enable in [
        "e[i]",
        "e[j]",
        "f[i][j]",
        "outer",
        "inner",
        "e[i] or f[i][j]",
    ] {
        packed::reject(&source.replace("EN", enable), DUPLICATE);
    }
}

#[test]
fn declarations_with_identical_names_in_different_branches_can_disagree() {
    packed::reject(
        r#"
cell Top<A: bool = true, B: bool = true>(a: in Bit, b: in Bit, q: inout Bit) {
    if A {
        signal enable: Bit := a
        q := select { enable => zero<Bit>(), default => z<Bit>() }
    }
    if B {
        signal enable: Bit := b
        q := select { not enable => not zero<Bit>(), default => z<Bit>() }
    }
}
"#,
        DUPLICATE,
    );
}

#[test]
fn shared_factors_and_local_enables_at_the_same_lane_remain_complementary() {
    let source = r#"
cell Top<N: nat = 2>(e: in [N] Bit, g: in Bit, q: inout [N+1] Bit, same: inout [N] Bit) {
    for i in 0..N {
        signal enable: Bit := e[i]
        q[i+1] := select priority { g and enable => zero<Bit>(), default => z<Bit>() }
        q[i] := select priority { not g and not enable => not zero<Bit>(), default => z<Bit>() }
        same[i] := select priority { enable => zero<Bit>(), default => z<Bit>() }
        same[i] := select priority { not enable => not zero<Bit>(), default => z<Bit>() }
    }
}
"#;
    packed::verify(
        source,
        &[
            json!({"drive":{"e":1,"g":1,"q":"zzz","same":"zz"},"expect":{"q":"z0z","same":2}}),
            json!({"drive":{"e":1,"g":0,"q":"zzz","same":"zz"},"expect":{"q":"z1z","same":2}}),
        ],
        r#"module bench;
        bit [1:0] e;
        bit g;
        tri [2:0] q;
        tri [1:0] same;
        logic [2:0] expected;
        Top dut(.*);
        initial begin
            for (int t=0; t<8; t++) begin
                {g,e}=t[2:0]; #1;
                expected='z;
                for (int i=0; i<2; i++) begin
                    if (g && e[i]) expected[i+1]=0;
                    if (!g && !e[i]) expected[i]=1;
                end
                if (q !== expected || same !== ~e) $fatal(1,"wrong drive at input %d",t);
            end
        end
        endmodule"#,
    );
    packed::reject(&source.replace("not g and", "g and"), DUPLICATE);
}

#[test]
fn exact_negations_still_work_beyond_the_boolean_expansion_limit() {
    let source = r#"
cell Top(e: in [65] Bit, q: inout Bit) {
    q := select { EN => zero<Bit>(), default => z<Bit>() }
    q := select { not (EN) => not zero<Bit>(), default => z<Bit>() }
}
"#;
    let guard = (0..65)
        .map(|i| format!("e[{i}]"))
        .collect::<Vec<_>>()
        .join(" or ");
    packed::verify(
        &source.replace("EN", &guard),
        &[
            json!({"drive":{"e":0,"q":"z"},"expect":{"q":1}}),
            json!({"drive":{"e":1,"q":"z"},"expect":{"q":0}}),
        ],
        r#"module bench;
        bit [64:0] e;
        tri q;
        Top dut(.*);
        initial begin
            e='0; #1; if (q !== 1'b1) $fatal;
            e[64]=1; #1; if (q !== 1'b0) $fatal;
        end
        endmodule"#,
    );
}
