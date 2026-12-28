#[path = "support/packed_test.rs"]
mod packed;

#[test]
fn specialized_inout_writes_must_fit_the_selected_bus() {
    for write in [
        "q[7] := d",
        "if K <= 3 { q[7] := d } else { q[0] := d }",
        "if K > 3 { q[0] := d } else { q[7] := d }",
    ] {
        let source = format!(
            "cell Drive<K: nat = 3>(q: inout [pow2(K)] Bit, d: in Bit) {{
                {write}
            }}
            cell Top(q: inout [4] Bit, d: in Bit) {{ place Drive<2>(q: q, d: d) }}"
        );
        packed::reject(&source, "E_MIDDLE_DRIVER_PLACE_OUT_OF_BOUNDS");
    }
}

#[test]
fn inactive_write_leaves_the_other_pins_floating() {
    let source = "cell Drive<K: nat = 3>(q: inout [pow2(K)] Bit, d: in Bit) {
        if K == 3 { q[7] := d } else { q[0] := d }
    }
    cell Top(q: inout [4] Bit, d: in Bit, tap: out Bit) {
        place Drive<2>(q: q, d: d)
        tap := q[0]
    }";
    let stimulus: Vec<_> = (0..2)
        .map(|d| serde_json::json!({"drive": {"d": d}, "expect": {"tap": d}}))
        .collect();
    packed::verify(
        source,
        &stimulus,
        r#"module bench;
            wire [3:0] q;
            reg d;
            wire tap;
            Top dut(.*);
            initial begin
                for (int i = 0; i < 2; ++i) begin
                    d = i[0];
                    #1;
                    if (tap !== d || q !== {3'bzzz,d}) $fatal(1, "wrong bus %b", q);
                end
                $finish;
            end
        endmodule"#,
    );
}
