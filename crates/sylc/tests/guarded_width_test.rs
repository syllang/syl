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
