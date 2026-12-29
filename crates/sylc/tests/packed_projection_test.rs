#[path = "support/packed_test.rs"]
mod packed;

use serde_json::json;

const READ: &str = r#"
bundle Pair { x: Bit y: Bit }
cell Top<N: nat = 2>(d: in [N][N+1] Pair, q: out [N] Pair) {
    for i in 0..N {
        for j in 0..N+1 { signal member: Bit := d[i][j].x }
        q[i] := d[i][i]
    }
}
"#;

#[test]
fn nested_reads_check_each_index_against_its_own_extent() {
    // Row 0 starts at bit 0. Row 1 starts at bit 6, with its second pair
    // at bits 9:8. Reading a diagonal is legal even though it would not
    // suffice to drive a whole matrix.
    packed::verify(
        READ,
        &[json!({"drive":{"d":0xb76}, "expect":{"q":14}})],
        r#"module bench;
        bit [11:0] d;
        wire [3:0] q;
        Top dut(.*);
        initial begin
            d=12'hb76; #1;
            if (q !== {d[9:8],d[1:0]}) $fatal(1, "wrong nested projection");
        end
        endmodule"#,
    );
    for invalid in ["d[i+1][j].x", "d[i][j+1].x", "d[j][i].x"] {
        packed::reject(
            &READ.replace("d[i][j].x", invalid),
            "E_MIDDLE_DRIVER_PLACE_OUT_OF_BOUNDS",
        );
    }
}

#[test]
fn whole_and_field_conflicts_locate_the_nested_field_in_either_order() {
    let whole = "q[i] := d[i]";
    let field = "q[i].p.y := d[i].p.x";
    for (first, second) in [(field, whole), (whole, field), (field, field)] {
        let source = format!(
            r#"
bundle Pair {{ x: Bit y: Bit }}
bundle Tagged {{ tag: Bit p: Pair tail: UInt<3> }}
cell Top<N: nat = 3>(d: in [N] Tagged, q: out [N] Tagged) {{
    for i in 0..N {{ {first} {second} }}
}}
"#
        );
        packed::reject(&source, "duplicate hardware driver for q[*].p.y");
        packed::reject(&source, "previous driver claim");
        packed::reject(&source, "field q[*].p.y declared here");
    }
}

#[test]
fn array_view_conflicts_keep_the_index_on_the_interface() {
    packed::reject(
        r#"
bundle Pair { x: Bit y: Bit }
interface Bus {
    req: Pair rsp: Pair
    view target { in req out rsp }
}
cell Top<N: nat = 3>(bus: in [N] Bus.target) {
    for i in 0..N {
        bus[i].rsp := bus[i].req
        bus[i].rsp.x := 1
    }
}
"#,
        "duplicate hardware driver for bus[*].rsp.x",
    );
}

#[test]
fn a_single_field_wrapper_preserves_its_only_childs_index_domain() {
    let source = r#"
bundle Payload<W: nat> { data: [W] Bit }
bundle Wrapper<W: nat> { inner: Payload<W> }
cell Top<N: nat = 2, W: nat = 3>(d: in [N] Wrapper<W>, q: out [N] Wrapper<W>) {
    for i in 0..N {
        for j in 0..W { signal selected: Bit := d[i].inner.data[j] }
        q[i] := d[i]
    }
}
"#;
    packed::verify(
        source,
        &[json!({"drive":{"d":39},"expect":{"q":39}})],
        r#"module bench;
        bit [5:0] d;
        wire [5:0] q;
        Top dut(.*);
        initial begin
            d=6'd39; #1;
            if (q !== d) $fatal(1,"wrong wrapper value");
        end
        endmodule"#,
    );
    packed::reject(
        &source.replace("data[j]", "data[j+1]"),
        "E_MIDDLE_DRIVER_PLACE_OUT_OF_BOUNDS",
    );
}
