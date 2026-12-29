#[path = "support/packed_test.rs"]
mod packed;

const BOUNDS: &str = "E_MIDDLE_DRIVER_PLACE_OUT_OF_BOUNDS";

#[test]
fn nested_reads_and_pin_writes_follow_the_specialized_width() {
    let source = "cell Tap<K:nat=2>(x:in [pow2(K)]Bit, q:inout [pow2(K)]Bit, d:in Bit, y:out Bit) {
        if K >= 3 {
            if K < 4 { y := x[7] } else { y := x[15] }
        } else { y := x[0] }
        if K < 3 { q[0] := d } else { q[7] := d }
    }
    cell Top(x:in [4]Bit, wide:in [8]Bit, d:in Bit, q:inout [4]Bit, r:inout [8]Bit,
             a:out Bit, b:out Bit) {
        place Tap(x:x, q:q, d:d, y:a)
        place Tap<3>(x:wide, q:r, d:d, y:b)
    }";
    let vectors: Vec<_> = (0..8)
        .map(|n| {
            let d = n >> 2;
            serde_json::json!({
                "drive": {"x":n & 1, "wide":(n & 2) << 6, "d":d},
                "expect": {"a":n & 1, "b":(n >> 1) & 1,
                           "q":format!("zzz{d}"), "r":format!("{d}zzzzzzz")}
            })
        })
        .collect();
    packed::verify(
        source,
        &vectors,
        r#"module bench;
            reg [3:0] x;
            reg [7:0] wide;
            reg d;
            wire [3:0] q;
            wire [7:0] r;
            wire a, b;
            Top dut(.*);
            initial begin
                for (integer i = 0; i < 8; ++i) begin
                    x = {3'b0, i[0]};
                    wide = {i[1], 7'b0};
                    d = i[2];
                    #1;
                    if (a !== x[0] || b !== wide[7] || q !== {3'bzzz,d} || r !== {d,7'bz})
                        $fatal(1, "wrong guarded tap or drive at %d", i);
                end
                $finish;
            end
        endmodule"#,
    );
}

#[test]
fn placements_recheck_newly_activated_reads_and_writes() {
    for body in [
        "if K >= 3 { y := x[8] } else { y := x[0] }",
        "if K < 3 { q[0] := d } else { q[8] := d } y := d",
        "if K >= 3 { if K == 3 { y := x[8] } else { y := d } } else { y := d }",
    ] {
        let source = format!(
            "cell Tap<K:nat=2>(x:in [pow2(K)]Bit, q:inout [pow2(K)]Bit, d:in Bit, y:out Bit) {{
                {body}
            }}
            cell Top(x:in [8]Bit, q:inout [8]Bit, d:in Bit, y:out Bit) {{
                place Tap<3>(x:x, q:q, d:d, y:y)
            }}"
        );
        packed::reject(&source, BOUNDS);
        packed::reject(&source, "projection in the instantiated cell");
    }
}

#[test]
fn unknown_guards_and_invalid_inner_indices_keep_their_errors() {
    for source in [
        "cell Tap<K:nat=2>(x:in [pow2(K)]Bit, y:out Bit) {
            if K >= 2 { y := x[7] } else { y := x[0] }
        }",
        "cell Tap<A:bool, K:nat=2>(x:in [pow2(K)]Bit, y:out Bit) {
            if A { y := x[7] } else { y := x[0] }
        }",
        "cell Tap<K:nat=2>(x:in [pow2(K)]UInt<4>, y:out Bit) {
            if K >= 3 { y := x[7][4] } else { y := x[0][0] }
        }",
    ] {
        packed::reject(source, BOUNDS);
    }
}

#[test]
fn known_inner_conditions_survive_unknown_outer_parameters() {
    for branch in [
        "if A { if K >= 3 { y:=x[7] } else { y:=x[0] } } else { y:=x[0] }",
        "if A && K >= 3 { y:=x[7] } else { y:=x[0] }",
        "if K >= 3 && A { y:=x[7] } else { y:=x[0] }",
        "if !A || K < 3 { y:=x[0] } else { y:=x[7] }",
        "if !(K < 3 || !A) { y:=x[7] } else { y:=x[0] }",
    ] {
        let source = format!(
            "cell Tap<A:bool, K:nat=2>(x:in [pow2(K)]Bit, y:out Bit) {{ {branch} }}
            cell Forward<FLAG:bool, N:nat=2>(x:in [pow2(N)]Bit, y:out Bit) {{
                place Tap<FLAG,N>(x:x, y:y)
            }}
            cell Top(x:in [4]Bit, wide:in [8]Bit, a:out Bit, b:out Bit, c:out Bit) {{
                place Forward<true,2>(x:x, y:a)
                place Forward<true,3>(x:wide, y:b)
                place Forward<false,3>(x:wide, y:c)
            }}"
        );
        packed::verify(
            &source,
            &[
                serde_json::json!({"drive":{"x":1,"wide":128},"expect":{"a":1,"b":1,"c":0}}),
                serde_json::json!({"drive":{"x":0,"wide":1},"expect":{"a":0,"b":0,"c":1}}),
            ],
            r#"module bench;
                reg [3:0] x;
                reg [7:0] wide;
                wire a,b,c;
                Top dut(.*);
                initial begin
                    x=1; wide=128; #1; if ({a,b,c} !== 3'b110) $fatal;
                    x=0; wide=1; #1; if ({a,b,c} !== 3'b001) $fatal;
                    $finish;
                end
            endmodule"#,
        );
        let bad = source.replace("x[7]", "x[8]");
        packed::reject(&bad, BOUNDS);
        packed::reject(&bad, "projection in the instantiated cell");
    }
}

#[test]
fn the_width_guard_can_be_inside_or_outside_the_generate_loop() {
    for body in [
        "if K >= 3 { for i in 0..C { y[i] := x[7] } } else { y := zero<[C]Bit>() }",
        "for i in 0..C { if K >= 3 { y[i] := x[7] } else { y[i] := zero<Bit>() } }",
    ] {
        let source = format!(
            "cell Tap<K:nat=2, C:nat=2>(x:in [pow2(K)]Bit, y:out [C]Bit) {{ {body} }}
             cell Top(x:in [4]Bit, wide:in [8]Bit, a:out [2]Bit, b:out [2]Bit) {{
                 place Tap<2,2>(x:x, y:a)
                 place Tap<3,2>(x:wide, y:b)
             }}"
        );
        packed::verify(
            &source,
            &[serde_json::json!({"drive":{"x":15,"wide":128},"expect":{"a":0,"b":3}})],
            r#"module bench;
                wire [1:0] a,b;
                Top dut(.x(4'hf), .wide(8'h80), .a(a), .b(b));
                initial begin
                    #1; if (a !== 0 || b !== 3) $fatal;
                    $finish;
                end
            endmodule"#,
        );
        packed::reject(&source.replace("x[7]", "x[8]"), BOUNDS);
    }
}

#[test]
fn only_proven_empty_default_loops_can_skip_a_narrow_pin_check() {
    let source = "cell Drive<K:nat=2, C:nat=0>(q:inout [pow2(K)]Bit, d:in Bit) {
        for i in 0..C { q[7] := d }
    }
    cell Top(p:inout [4]Bit, q:inout [8]Bit, d:in Bit) {
        place Drive<2,0>(q:p, d:d)
        place Drive<3,1>(q:q, d:d)
    }";
    packed::verify(
        source,
        &[serde_json::json!({"drive":{"d":1},"expect":{"p":"zzzz","q":"1zzzzzzz"}})],
        r#"module bench;
            wire [3:0] p;
            wire [7:0] q;
            Top dut(.p(p), .q(q), .d(1'b1));
            initial begin
                #1; if (p !== 4'bz || q !== 8'b1zzzzzzz) $fatal;
                $finish;
            end
        endmodule"#,
    );
    packed::reject(&source.replace("Drive<2,0>", "Drive<2,1>"), BOUNDS);
    packed::reject(&source.replace("C:nat=0", "C:nat"), BOUNDS);
}
