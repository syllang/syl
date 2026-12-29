#[path = "../examples/fixtures/compile_test.rs"]
mod fixture;
#[path = "fixtures/rtl_test.rs"]
mod rtl;

use std::collections::BTreeMap;
use syl_emit::SystemVerilogBackend;
use syl_sim::{ParamValue, SimDesign, Simulator, Value};

#[test]
fn generated_declarations_shadow_outer_hardware_only_inside_the_block() {
    let src = "cell Masked<A: bool = true, D: Domain>(
        clk: in Clock<D>, addr: in UInt<1>, x: in Bit, y: out Bit, z: out Bit,
        q: out Bit, r: out Bit,
    ) {
        signal p: Bit := x
        mem store: [2] Bit
        mem_write(store, clk, 1, addr, x)
        if A {
            signal p: Bit := not x
            mem store: [2] Bit
            mem_write(store, clk, 1, addr, not x)
            q := store[addr]
            y := p
        } else {
            q := store[addr]
            y := p
        }
        z := p
        r := store[addr]
    }";
    let out = fixture::compile(&[("probe", src)]);
    let sv = SystemVerilogBackend::new()
        .emit(out.hwir().unwrap())
        .unwrap();
    for enabled in [false, true] {
        let params = BTreeMap::from([("A".into(), ParamValue::Bool(enabled))]);
        let d = SimDesign::lower(&out, "Masked", &params).unwrap();
        assert_eq!(d.memories.len(), 1 + usize::from(enabled));
        let mut s = Simulator::new(&d);
        for x in [0, 1, 0] {
            s.drive_named("addr", Value::from_u64(1, 0)).unwrap();
            s.drive_named("x", Value::from_u64(1, x)).unwrap();
            s.tick("clk").unwrap();
            let inner = x ^ u64::from(enabled);
            for (port, value) in [("q", inner), ("r", x), ("y", inner), ("z", x)] {
                assert_eq!(
                    s.read_named(port).unwrap().as_u64(),
                    Some(value),
                    "{port}, A={enabled}"
                );
            }
        }
        let a = u8::from(enabled);
        rtl::replay(
            &sv,
            &format!(
                r#"
module bench;
    reg clk=0, addr=0, x=0;
    wire y,z,q,r;
    Masked #(.A({a})) dut (.*);
    initial begin
        repeat (3) begin
            #5 clk=1;
            #1 if (q !== (x ^ 1'b{a}) || y !== q || z !== x || r !== x) $fatal;
            #4 clk=0;
            x = ~x;
        end
        $display("PASS");
        $finish;
    end
endmodule
"#
            ),
        );
    }
}

#[test]
fn updates_of_enclosing_registers_sample_the_active_branch() {
    let src = "cell Capture<A: bool = true, D: Domain>(
        clk: in Clock<D>, rst: in Reset<D>, x: in Bit,
        y: out Bit, z: out Bit, held: out Bit,
    ) {
        signal p: Bit := x
        signal r: Bit := x
        reg direct: Bit reset(rst, 0)
        reg delayed: Bit reset(rst, 0)
        reg enabled: Bit reset(rst, 0)
        if A {
            signal p: Bit := not x
            reg r: Bit reset(rst, 0)
            next r := not x
            next direct := p
            next delayed := r
            next enabled := p
        } else {
            next direct := p
            next delayed := r
        }
        y := direct
        z := delayed
        held := enabled
    }";
    let out = fixture::compile(&[("probe", src)]);
    let sv = SystemVerilogBackend::new()
        .emit(out.hwir().unwrap())
        .unwrap();
    for enabled in [false, true] {
        let params = BTreeMap::from([("A".into(), ParamValue::Bool(enabled))]);
        let d = SimDesign::lower(&out, "Capture", &params).unwrap();
        let mut s = Simulator::new(&d);
        let mut prev = 0;
        let mut bench = format!(
            r#"
module bench;
    reg clk=0, rst=0, x=0;
    wire y,z,held;
    Capture #(.A({})) dut (.*);
    initial begin
"#,
            u8::from(enabled)
        );
        for (rst, x) in [(1, 0), (0, 0), (0, 0), (0, 1), (0, 1), (0, 0)] {
            s.drive_named("rst", Value::from_u64(1, rst)).unwrap();
            s.drive_named("x", Value::from_u64(1, x)).unwrap();
            s.tick("clk").unwrap();
            let y = if rst != 0 { 0 } else { x ^ u64::from(enabled) };
            let z = if enabled { prev } else { y };
            let held = if enabled { y } else { 0 };
            for (port, value) in [("y", y), ("z", z), ("held", held)] {
                assert_eq!(
                    s.read_named(port).unwrap().as_u64(),
                    Some(value),
                    "{port}, A={enabled}"
                );
            }
            bench.push_str(&format!("rst={rst}; x={x}; #5 clk=1; #1 if (y!=={y} || z!=={z} || held!=={held}) $fatal; #4 clk=0;\n"));
            prev = y;
        }
        bench.push_str("        $display(\"PASS\"); $finish; end endmodule\n");
        rtl::replay(&sv, &bench);
    }
}

#[test]
fn captured_aliases_retain_outer_signals_and_ports() {
    for condition in ["A", "true"] {
        let src = format!(
            "cell Alias<A:bool>(x:in Bit, y:out Bit, z:out Bit, r:out Bit, p_out:out Bit) {{
            signal p:Bit := x
            signal q:Bit := p
            let orig = p
            let inverse = not p
            let input_copy = x
            if {condition} {{
                signal p:Bit := not q
                signal x:Bit := 0
                y := orig
                z := inverse
                r := input_copy
                p_out := p
            }} else {{
                y := p
                z := not p
                r := x
                p_out := not q
            }}
        }}"
        );
        let out = fixture::compile(&[("probe", &src)]);
        let sv = SystemVerilogBackend::new()
            .emit(out.hwir().unwrap())
            .unwrap();
        for enabled in [true, false] {
            let params = BTreeMap::from([("A".into(), ParamValue::Bool(enabled))]);
            let d = SimDesign::lower(&out, "Alias", &params).unwrap();
            let mut s = Simulator::new(&d);
            for x in [0, 1] {
                s.drive_named("x", Value::from_u64(1, x)).unwrap();
                s.eval_comb().unwrap();
                for (port, value) in [("y", x), ("z", x ^ 1), ("r", x), ("p_out", x ^ 1)] {
                    assert_eq!(
                        s.read_named(port).unwrap().as_u64(),
                        Some(value),
                        "{condition}, A={enabled}, {port}"
                    );
                }
            }
            rtl::replay(
                &sv,
                &format!(
                    r#"
module bench;
    reg x=0;
    wire y,z,r,p_out;
    Alias #(.A({})) dut (.*);
    initial begin
        repeat (2) begin
            #1 if (y!==x || z!==~x || r!==x || p_out!==~x) $fatal;
            x=~x;
        end
        $display("PASS"); $finish;
    end
endmodule
"#,
                    u8::from(enabled)
                ),
            );
        }
    }
}

#[test]
fn clocked_declarations_can_shadow_and_still_read_the_outer_register() {
    let src = "cell Clocked<A: bool, D: Domain>(clk:in Clock<D>, i:in Bit, y:out Bit, z:out Bit) {
        reg p: Bit
        next p := i
        let captured = p
        if A {
            reg p: Bit
            next p := not i
            y := p
            z := captured
        } else {
            y := p
            z := captured
        }
    }";
    let out = fixture::compile(&[("probe", src)]);
    let sv = SystemVerilogBackend::new()
        .emit(out.hwir().unwrap())
        .unwrap();
    for enabled in [false, true] {
        let params = BTreeMap::from([("A".into(), ParamValue::Bool(enabled))]);
        let d = SimDesign::lower(&out, "Clocked", &params).unwrap();
        assert_eq!(d.regs.len(), 1 + usize::from(enabled));
        let mut s = Simulator::new(&d);
        for i in [0, 1, 0] {
            s.drive_named("i", Value::from_u64(1, i)).unwrap();
            s.tick("clk").unwrap();
            assert_eq!(
                s.read_named("y").unwrap().as_u64(),
                Some(i ^ u64::from(enabled))
            );
            assert_eq!(s.read_named("z").unwrap().as_u64(), Some(i));
        }
        let a = u8::from(enabled);
        rtl::replay(
            &sv,
            &format!(
                r#"
module bench;
    reg clk=0,i=0;
    wire y,z;
    Clocked #(.A({a})) dut (.*);
    initial begin
        repeat (3) begin
            #5 clk=1;
            #1 if (y !== (i ^ 1'b{a}) || z !== i) $fatal;
            #4 clk=0; i=~i;
        end
        $display("PASS"); $finish;
    end
endmodule
"#
            ),
        );
    }
}

#[test]
fn declarations_do_not_capture_earlier_updates_or_their_own_initializers() {
    let src = "cell Scopes<A:bool,D:Domain>(
        clk:in Clock<D>, rst:in Reset<D>, i:in UInt<8>, k:in Bit,
        outer:out UInt<8>, inner:out Bit, masked:out Bit, loaded:out Bit,
    ) {
        reg p:UInt<8> reset(rst, 0)
        signal b:Bit:=k
        signal q:Bit:=k
        if A {
            next p:=i
            reg p:Bit reset(rst,0)
            next p:=not k
            inner:=p
            signal b:Bit:=not b
            reg q:Bit reset(rst,q)
            next q:=k
            loaded:=q
            signal k:Bit:=not k
            masked:=b and k
        } else {
            next p:=not i
            inner:=k
            masked:=b
            loaded:=q
        }
        outer:=p
    }
    cell InlineScopes<A:bool,D:Domain>(
        clk:in Clock<D>, rst:in Reset<D>, i:in UInt<8>, k:in Bit,
        outer:out UInt<8>, inner:out Bit, masked:out Bit, loaded:out Bit,
    ) {
        inplace Scopes<A,D>(
            clk:clk, rst:rst, i:i, k:k, outer:outer, inner:inner, masked:masked, loaded:loaded,
        )
    }";
    let out = fixture::compile(&[("probe", src)]);
    let sv = SystemVerilogBackend::new()
        .emit(out.hwir().unwrap())
        .unwrap();
    for top in ["Scopes", "InlineScopes"] {
        for enabled in [false, true] {
            let parameters = BTreeMap::from([("A".into(), ParamValue::Bool(enabled))]);
            let design = SimDesign::lower(&out, top, &parameters).unwrap();
            let mut sim = Simulator::new(&design);
            let mut bench = format!(
                r#"module bench;
    reg clk=0,rst,k;
    reg [7:0] i;
    wire [7:0] outer;
    wire inner,masked,loaded;
    {top} #(.A({})) dut(.*);
    initial begin
"#,
                u8::from(enabled)
            );
            for (rst, i, k) in [(1, 0xff, 1), (0, 0xa5, 0), (0, 0x76, 1), (1, 0x13, 0)] {
                sim.drive_named("rst", Value::from_u64(1, rst)).unwrap();
                sim.drive_named("i", Value::from_u64(8, i)).unwrap();
                sim.drive_named("k", Value::from_u64(1, k)).unwrap();
                sim.tick("clk").unwrap();
                let outer = if rst != 0 {
                    0
                } else if enabled {
                    i
                } else {
                    i ^ 0xff
                };
                let masked = k ^ u64::from(enabled);
                let inner = if enabled && rst != 0 { 0 } else { masked };
                for (port, expected) in [
                    ("outer", outer),
                    ("inner", inner),
                    ("masked", masked),
                    ("loaded", k),
                ] {
                    assert_eq!(
                        sim.read_named(port).unwrap().as_u64(),
                        Some(expected),
                        "{top} A={enabled} {port} rst={rst} i={i} k={k}"
                    );
                }
                bench.push_str(&format!(
                    "rst={rst}; i={i}; k={k}; #5 clk=1; #1 if (outer!==8'd{outer} || inner!=={inner} || masked!=={masked} || loaded!=={k}) $fatal; #4 clk=0;\n"
                ));
            }
            bench.push_str("$display(\"PASS\"); $finish; end endmodule\n");
            rtl::replay(&sv, &bench);
        }
    }
}

#[test]
fn constant_folded_siblings_keep_distinct_physical_declarations() {
    let src = "cell Folded(clk:in Clock, x:in Bit, y:out Bit, z:out Bit) {
        if true {
            signal p:Bit:=x reg r:Bit next r:=p y:=r
        }
        if false {} else {
            if true {
                signal p:Bit:=not x reg r:Bit next r:=p z:=r
            }
        }
    }";
    let out = fixture::compile(&[("probe", src)]);
    let design = SimDesign::lower(&out, "Folded", &Default::default()).unwrap();
    assert_eq!(design.regs.len(), 2);
    let mut sim = Simulator::new(&design);
    for x in [0, 1, 0] {
        sim.drive_named("x", Value::from_u64(1, x)).unwrap();
        sim.tick("clk").unwrap();
        assert_eq!(sim.read_named("y").unwrap().as_u64(), Some(x));
        assert_eq!(sim.read_named("z").unwrap().as_u64(), Some(x ^ 1));
    }
    let sv = SystemVerilogBackend::new()
        .emit(out.hwir().unwrap())
        .unwrap();
    rtl::replay(
        &sv,
        r#"
module bench;
    reg clk=0,x=0;
    wire y,z;
    Folded dut(.*);
    initial begin
        repeat(3) begin
            #5 clk=1;
            #1 if(y!==x || z!==~x) $fatal;
            #4 clk=0; x=~x;
        end
        $display("PASS"); $finish;
    end
endmodule
"#,
    );
}
