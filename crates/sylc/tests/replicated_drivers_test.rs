#[path = "support/packed_test.rs"]
mod packed;

const MASK_BANK: &str = r#"
    cell Gate(x: in Bit, mask: in Bit, y: out Bit) {
        y := x and mask
    }
    cell MaskBank<N: nat = 4, Masked: bool = true>(
        x: in [N] Bit, mask: in [N] Bit, y: out [N] Bit,
    ) {
        if Masked {
            let lanes = for i in 0..N {
                place Gate(x: x[i], mask: mask[i], y: y[i])
            }
        } else {
            y := x
        }
    }
"#;

#[test]
fn whole_vector_and_replicated_gates_cover_opposite_branches() {
    let source = format!(
        "{MASK_BANK} {}",
        r#"
        cell Top(x: in [5] Bit, mask: in [5] Bit, enabled: out [5] Bit, bypass: out [5] Bit) {
            place MaskBank<5, true>(x: x, mask: mask, y: enabled)
            place MaskBank<5, false>(x: x, mask: mask, y: bypass)
        }
        "#
    );
    let stimulus: Vec<_> = (0..32)
        .map(|x| {
            let mask = (11 * x + 7) & 31;
            serde_json::json!({
                "drive":{"x": x, "mask": mask},
                "expect":{"enabled": x & mask, "bypass": x}
            })
        })
        .collect();
    packed::verify(
        &source,
        &stimulus,
        r#"module bench;
            reg [4:0] x, mask;
            wire [4:0] enabled, bypass;
            Top dut(.*);
            initial begin
                for (int i = 0; i < 1024; i++) begin
                    {x, mask} = i[9:0];
                    #1;
                    if (enabled !== (x & mask) || bypass !== x)
                        $fatal(1, "wrong branch for x=%b mask=%b", x, mask);
                end
                $finish;
            end
        endmodule"#,
    );
}

#[test]
fn every_guard_and_every_lane_still_needs_a_unique_driver() {
    let undriven = "E_MIDDLE_UNDRIVEN_OUT";
    packed::reject(&MASK_BANK.replace("y := x\n", ""), undriven);
    let gate = "place Gate(x: x[i], mask: mask[i], y: y[i])";
    let nested = MASK_BANK
        .replace("Masked: bool", "Inner: bool, Masked: bool")
        .replace("let lanes = for", "for")
        .replace(gate, "if Inner { y[i] := x[i] }");
    packed::reject(&nested, undriven);
    let mismatch = MASK_BANK
        .replace("N: nat", "M: nat = 4, N: nat")
        .replace("0..N", "0..M");
    packed::reject(&mismatch, undriven);
    packed::reject(&mismatch, "E_MIDDLE_DRIVER_PLACE_OUT_OF_BOUNDS");
    for invalid in [
        MASK_BANK.replace(gate, &format!("{gate} {gate}")),
        MASK_BANK.replace("if Masked {", "if Masked { y := x"),
    ] {
        packed::reject(&invalid, "E_MIDDLE_DUPLICATE_HARDWARE_DRIVER");
    }
}

#[test]
fn guarded_local_words_keep_their_own_width_and_declaration() {
    let source = r#"
        cell Local<W: nat = 3, A: bool = false>(x: in [2] UInt<W>, y: out [2] UInt<W>) {
            signal lanes: [2] UInt<W>
            if A {
                lanes := x
            } else {
                lanes[0] := x[1]
                lanes[1] := x[0]
            }
            y := lanes
        }
        cell Top(x: in [2] UInt<4>, swapped: out [2] UInt<4>, intact: out [2] UInt<4>) {
            place Local<4, false>(x: x, y: swapped)
            place Local<4, true>(x: x, y: intact)
        }
    "#;
    packed::verify(
        source,
        &[serde_json::json!({"drive": {"x": 0xa6}, "expect": {"swapped": 0x6a, "intact": 0xa6}})],
        r#"module bench;
            reg [7:0] x;
            wire [7:0] swapped, intact;
            Top dut(.*);
            initial begin
                x = 8'ha6;
                #1;
                if (swapped !== 8'h6a || intact !== 8'ha6) $fatal(1, "wrong word width");
                $finish;
            end
        endmodule"#,
    );
    let missing = source.replace("lanes[1] := x[0]", "signal lanes: [2] UInt<W> := x");
    packed::reject(&missing, "E_MIDDLE_UNDRIVEN_SIGNAL");
    packed::reject(&missing, "E_MIDDLE_UNDRIVEN_READ");
}

#[test]
fn each_replicated_local_array_needs_its_own_driver() {
    let partial = r#"
        cell Bad<N: nat = 4>(x: in [N] Bit, y: out [N] [N] Bit) {
            for i in 0..N {
                signal lane: [N] Bit
                lane[i] := x[i]
                y[i] := lane
            }
        }
    "#;
    for bad in [
        partial.to_owned(),
        partial.replace("<N: nat = 4>", "").replace('N', "4"),
        partial
            .replace("N: nat", "W: nat = 3, N: nat")
            .replace("Bit", "UInt<W>"),
        partial
            .replace("N: nat", "A: bool = true, N: nat")
            .replace("signal lane:", "if A { signal lane:")
            .replace("y[i] := lane", "y[i] := lane } else { y[i] := x }"),
    ] {
        packed::reject(&bad, "E_MIDDLE_UNDRIVEN_SIGNAL");
        packed::reject(&bad, "E_MIDDLE_UNDRIVEN_READ");
    }
}

#[test]
fn loop_bounds_cannot_cancel_distinct_products() {
    let source = r#"
        cell Product<N: nat = 4, A: nat = 1, B: nat = 2, En: bool = true>(
            x: in [N] Bit, y: out [N] Bit,
        ) {
            if En {
                for i in 0..BOUND {
                    y[i] := x[i]
                }
            } else {
                y := x
            }
        }
    "#;
    for bound in ["N+(A+B*B)*A-(A+B)*B*A", "N+(A+B)*B*A-(A+B*B)*A"] {
        let bad = source.replace("BOUND", bound);
        packed::reject(&bad, "E_MIDDLE_UNDRIVEN_OUT");
        packed::reject(&bad, "E_MIDDLE_DRIVER_PLACE_OUT_OF_BOUNDS");
    }
}

#[test]
fn a_fully_driven_signal_can_be_read_in_an_independent_generate_scope() {
    let source = r#"
        cell Probe<N: nat = 4, A: bool = true>(x: in [N] Bit, y: out [N] Bit) {
            signal q: [N] Bit
            if A {
                for i in 0..N { q[i] := not x[i] }
            } else {
                q := x
            }
            for j in 0..N { y[j] := q[j] }
        }
        cell Top(x: in [5] Bit, inverted: out [5] Bit, intact: out [5] Bit) {
            place Probe<5, true>(x: x, y: inverted)
            place Probe<5, false>(x: x, y: intact)
        }
    "#;
    packed::verify(
        source,
        &[serde_json::json!({"drive": {"x": 0x12}, "expect": {"inverted": 0xd, "intact": 0x12}})],
        r#"module bench;
            reg [4:0] x;
            wire [4:0] inverted, intact;
            Top dut(.*);
            initial begin
                for (int i = 0; i < 32; i++) begin
                    x = i[4:0];
                    #1;
                    if (inverted !== ~x || intact !== x) $fatal(1, "wrong read");
                end
                $finish;
            end
        endmodule"#,
    );
    let missing = source.replace("q := x", "");
    packed::reject(&missing, "E_MIDDLE_UNDRIVEN_SIGNAL");
    packed::reject(&missing, "E_MIDDLE_UNDRIVEN_READ");
}

#[test]
fn a_valid_read_does_not_cover_another_projection_or_branch() {
    packed::reject(
        r#"
        cell Part(x: in Bit, y: out [2] Bit) {
            signal q: [2] Bit
            q[0] := x
            y[0] := q[0]
            y[1] := q[1]
        }
        "#,
        "E_MIDDLE_UNDRIVEN_READ",
    );
    packed::reject(
        r#"
        cell Branch<N: nat = 4, A: bool = true>(x: in [N] Bit, y: out [N] Bit) {
            signal q: [N] Bit
            if A { q := x y := q } else { y := q }
        }
        "#,
        "E_MIDDLE_UNDRIVEN_READ",
    );
}
