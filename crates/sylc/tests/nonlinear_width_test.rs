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
