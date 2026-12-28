#[path = "support/packed_test.rs"]
mod packed;

#[test]
fn assignments_covering_only_the_default_width_are_incomplete() {
    // Each default has two elements, but a legal override can require four.
    for (length, n) in [
        ("clog2(N)", 4),
        ("clog2(N + 1)", 3),
        ("pow2(N)", 1),
        ("min(4, N)", 2),
        ("max(2, N)", 1),
    ] {
        let partial = format!(
            "cell Bad<N: nat = {n}>(x: in Bit, y: out [{length}] Bit) {{
                y[0] := x
                y[1] := x
            }}"
        );
        packed::reject(&partial, "E_MIDDLE_UNDRIVEN_OUT");
        let local = format!(
            "cell Bad<N: nat = {n}>(x: in Bit, y: out [{length}] Bit) {{
                signal q: [{length}] Bit
                q[0] := x
                q[1] := x
                y := q
            }}"
        );
        packed::reject(&local, "E_MIDDLE_UNDRIVEN_SIGNAL");
        packed::reject(&local, "E_MIDDLE_UNDRIVEN_READ");
    }
}

#[test]
fn matching_loop_bounds_and_whole_connections_work_after_specialization() {
    for (length, default, actual) in [
        ("clog2(N + 1)", 3, 8),
        ("pow2(N + 1)", 0, 1),
        ("min(4, N + 1)", 1, 5),
        ("max(2, N + 1)", 1, 3),
    ] {
        let source = format!(
            "cell Pass<N: nat = {default}>(x: in [{length}] Bit, y: out [{length}] Bit) {{
                signal lanes: [{length}] Bit := x
                y := lanes
            }}
            cell Invert<N: nat = {default}>(x: in [{length}] Bit, y: out [{length}] Bit) {{
                for i in 0..{length} {{ y[i] := not x[i] }}
            }}
            cell Top(x: in [4] Bit, y: out [4] Bit, inv: out [4] Bit) {{
                place Pass<{actual}>(x: x, y: y)
                place Invert<{actual}>(x: x, y: inv)
            }}"
        );
        let stimulus: Vec<_> = (0..16)
            .map(|x| serde_json::json!({"drive": {"x": x}, "expect": {"y": x, "inv": x ^ 15}}))
            .collect();
        packed::verify(
            &source,
            &stimulus,
            r#"module bench;
                reg [3:0] x;
                wire [3:0] y, inv;
                Top dut(.*);
                initial begin
                    for (int i = 0; i < 16; ++i) begin
                        x = i;
                        #1;
                        if (y !== x || inv !== ~x) $fatal(1, "bad outputs at x=%b", x);
                    end
                    $finish;
                end
            endmodule"#,
        );
    }
}

#[test]
fn equal_defaults_do_not_prove_equal_loop_bounds() {
    for bound in ["clog2(M)", "pow2(1)", "min(2, N)", "max(2, M - 2)"] {
        let source = format!(
            "cell Bad<N: nat = 4, M: nat = 4>(x: in Bit, y: out [clog2(N)] Bit) {{
                for i in 0..{bound} {{ y[i] := x }}
            }}"
        );
        packed::reject(&source, "E_MIDDLE_UNDRIVEN_OUT");
    }
}

#[test]
fn projected_reads_must_fit_explicit_and_dependent_parameters() {
    for (length, default, actual) in [
        ("clog2(K)", 16, 4),
        ("pow2(K)", 2, 1),
        ("min(K, 4)", 4, 2),
        ("max(1, K)", 4, 2),
    ] {
        let source = format!(
            "cell Lookup<K: nat = {default}>(x: in [{length}] Bit, tap: out Bit) {{
                tap := x[3]
             }}
             cell Top(x: in [2] Bit, y: out Bit) {{ place Lookup<{actual}>(x: x, tap: y) }}"
        );
        packed::reject(&source, "E_MIDDLE_DRIVER_PLACE_OUT_OF_BOUNDS");
    }
    for (params, actual, read) in [
        ("K: nat = 3", 2, "q := x[7]"),
        ("A: nat = 2, K: nat = A + 1", 1, "q := x[7]"),
        (
            "K: nat = 3",
            2,
            "if K <= 3 { q := x[7] } else { q := x[0] }",
        ),
        ("K: nat = 3", 2, "if K > 3 { q := x[0] } else { q := x[7] }"),
    ] {
        let source = format!(
            "cell Lookup<{params}>(x: in [pow2(K)] UInt<8>) -> q: UInt<8> {{ {read} }}
             cell Top(x: in [4] UInt<8>, y: out UInt<8>) {{
                let tap = place Lookup<{actual}>(x: x)
                y := tap
             }}"
        );
        packed::reject(&source, "E_MIDDLE_DRIVER_PLACE_OUT_OF_BOUNDS");
        packed::reject(&source, "projection in the instantiated cell");
    }
}

#[test]
fn placements_keep_inactive_reads_out_of_bounds_checks() {
    let source = "cell Lookup<K: nat = 3>(x: in [pow2(K)] Bit, tap: out Bit) { tap := x[7] }
        cell Guarded<K: nat = 3>(x: in [pow2(K)] Bit, tap: out Bit) {
            if K == 3 { tap := x[7] } else { tap := x[0] }
        }
        cell Top(x: in [16] Bit, y: in [8] Bit, z: in [4] Bit,
                 a: out Bit, b: out Bit, c: out Bit) {
            place Lookup<4>(x: x, tap: a)
            place Lookup<3>(x: y, tap: b)
            place Guarded<2>(x: z, tap: c)
        }";
    let stimulus: Vec<_> = (0..8)
        .map(|i| {
            serde_json::json!({
                "drive": {"x": (i & 1) << 7, "y": (i & 2) << 6, "z": i >> 2},
                "expect": {"a": i & 1, "b": (i >> 1) & 1, "c": i >> 2}
            })
        })
        .collect();
    packed::verify(
        source,
        &stimulus,
        r#"module bench;
            reg [15:0] x;
            reg [7:0] y;
            reg [3:0] z;
            wire a, b, c;
            Top dut(.*);
            initial begin
                for (int i = 0; i < 8; ++i) begin
                    x = (i & 1) << 7;
                    y = (i & 2) << 6;
                    z = i >> 2;
                    #1;
                    if ({c,b,a} !== i[2:0]) $fatal(1, "bad taps at i=%d", i);
                end
                $finish;
            end
        endmodule"#,
    );
}
