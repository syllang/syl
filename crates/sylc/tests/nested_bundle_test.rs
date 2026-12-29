use std::{fs, process::Command};

#[path = "support/simulation_dir_test.rs"]
mod simulation_dir;
use simulation_dir::{SimulationDir, run, tool_available};

#[test]
fn nested_packed_projections_preserve_offsets_and_concrete_payload_widths() {
    let work = SimulationDir::new("nested_projection");
    let write = |name: &str, data: &str| fs::write(work.0.join(name), data).unwrap();
    write(
        "design.syl",
        r#"
bundle Flag { data:Bit }
bundle Single { flag:Flag }
bundle Inner<T> { prefix:Bit, data:T, flag:Bit }
bundle Meta<T> { tag:UInt<3>, inner:Inner<T>, tail:UInt<2> }
bundle Packet<T> { head:Bit, meta:Meta<T>, last:Bit }
interface Bus<T> { payload:T view read { in payload } }
map echo<T>(p:Packet<T>) -> Packet<T> = p
map extract<T>(p:Packet<T>) -> T = echo<T>(p).meta.inner.data
map read<T>(this p:Packet<T>) -> T = p.meta.inner.data
map relay<T>(p:Packet<T>) -> T = p.read()
cell Relay<T>(p:in Packet<T>) -> y:T { y := relay<T>(p) }
cell Top(
    one:in Single, p:in Packet<UInt<7>>, lanes:in [2] Packet<UInt<7>>,
    bus:in Bus<Packet<UInt<7>>>.read, x:in UInt<7>,
    flag:out Bit, direct:out UInt<7>, method:out UInt<7>, mapped:out UInt<7>,
    lane:out UInt<7>, from_bus:out UInt<7>, inlined:out UInt<7>,
    rebuilt:out Packet<UInt<7>>,
) {
    flag := one.flag.data
    direct := (p.meta).inner.data
    method := lanes[0].read()
    mapped := extract<UInt<7>>(p)
    lane := lanes[one.flag.data].meta.inner.data
    from_bus := bus.payload.meta.inner.data
    let nested = inplace Relay<UInt<7>>(p:lanes[1])
    inlined := nested
    rebuilt.head := 1
    rebuilt.meta.tag := 5
    rebuilt.meta.inner.prefix := 0
    rebuilt.meta.inner.data := x
    rebuilt.meta.inner.flag := 1
    rebuilt.meta.tail := 2
    rebuilt.last := 0
}
"#,
    );
    write(
        "input.json",
        r#"[{
    "drive":{"one":1,"p":44374,"lanes":3295708204,"bus_payload":33886,"x":103},
    "expect":{"flag":1,"direct":85,"method":66,"mapped":85,"lane":71,"from_bus":69,"inlined":71,"rebuilt":54908}
}]
"#,
    );
    let sylc = || {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_sylc"));
        cmd.current_dir(&work.0);
        cmd
    };
    let native = run(
        sylc().args([
            "sim",
            "design.syl",
            "--top",
            "Top",
            "--stimulus",
            "input.json",
        ]),
        "simulate nested projections",
    );
    let text = String::from_utf8(native.stdout).unwrap();
    for expected in [
        "flag=1",
        "direct=1010101",
        "method=1000010",
        "mapped=1010101",
        "lane=1000111",
        "from_bus=1000101",
        "inlined=1000111",
        "rebuilt=1101011001111100",
    ] {
        assert!(text.lines().any(|line| line == expected), "{text}");
    }
    run(
        sylc().args(["emit", "design.syl", "--out", "design.sv"]),
        "emit nested projections",
    );
    if !tool_available("iverilog") {
        return;
    }
    write(
        "bench.sv",
        r#"module bench;
        bit one;
        bit [15:0] p, bus_payload;
        bit [31:0] lanes;
        bit [6:0] x;
        wire flag;
        wire [6:0] direct, method, mapped, lane, from_bus, inlined;
        wire [15:0] rebuilt;
        Top dut(.*);
        initial begin
            for (int i = 0; i < 128; i++) begin
                p = {5'h13, i[6:0], 4'h9};
                lanes = {~p,p};
                bus_payload = {p[7:0],p[15:8]};
                one = i[0]; x = ~i[6:0]; #1;
                if (flag !== one || direct !== i[6:0] || method !== i[6:0] ||
                    mapped !== i[6:0] || inlined !== lanes[26:20] ||
                    lane !== (one ? lanes[26:20] : lanes[10:4]) ||
                    from_bus !== bus_payload[10:4] ||
                    rebuilt !== {5'b11010,x,4'b1100})
                    $fatal(1,"wrong nested field at vector %0d", i);
            end
            $finish;
        end
    endmodule"#,
    );
    run(
        Command::new("iverilog").current_dir(&work.0).args([
            "-g2012",
            "-s",
            "bench",
            "-o",
            "rtl",
            "design.sv",
            "bench.sv",
        ]),
        "Icarus compile",
    );
    run(
        Command::new("vvp").current_dir(&work.0).arg("rtl"),
        "Icarus run",
    );
}

#[test]
fn nested_map_results_retain_signedness_across_resize_and_right_shift() {
    let work = SimulationDir::new("signed_map");
    fs::write(
        work.0.join("design.syl"),
        r#"
bundle Inner<T> { data:T, flag:Bit }
bundle Frame<T> { tag:UInt<2>, inner:Inner<T> }
map field<T>(this p:Frame<T>) -> T = p.inner.data
map read(p:Frame<SInt<7>>) -> SInt<7> = p.inner.data
map widened(p:Frame<SInt<7>>) -> SInt<9> = resize<9>(read(p))
map generic(p:Frame<SInt<7>>) -> SInt<9> = resize<9>(field<SInt<7>>(p))
map shifted(p:Frame<SInt<7>>) -> SInt<7> = p.field() >> 1
map unsigned_value(p:Frame<UInt<7>>) -> UInt<9> = resize<9>(p.field())
map negative(p:Frame<SInt<7>>) -> Bit = p.inner.data < 0
map wrapped(p:Frame<SInt<7>>) -> Bit = (1 + p.field()) < 0
map opposite(p:Frame<SInt<7>>) -> Bit = -p.field() < 0
map converted(p:Frame<UInt<7>>) -> Bit = as_sint(pack(p.inner.data)) < 0
map enlarged(p:Frame<SInt<7>>) -> Bit = resize<9>(read(p)) < 0
cell Top(a:in Frame<SInt<7>>, b:in Frame<UInt<7>>,
         y:out SInt<9>, z:out SInt<9>, s:out SInt<7>, u:out UInt<9>,
         neg:out Bit, inc:out Bit, inv:out Bit, cast:out Bit, ext:out Bit) {
    y := widened(a)
    z := generic(a)
    s := shifted(a)
    u := unsigned_value(b)
    neg := negative(a)
    inc := wrapped(a)
    inv := opposite(a)
    cast := converted(b)
    ext := enlarged(a)
}
"#,
    )
    .unwrap();
    let stimulus: Vec<_> = (0..128u32)
        .map(|x| {
            let payload = (x << 1) | 0x201;
            let signed = if x & 64 == 0 { x } else { x | 384 };
            let shifted = (x >> 1) | (x & 64);
            serde_json::json!({
                "drive": {"a": payload, "b": payload},
                "expect": {
                    "y": signed, "z": signed, "s": shifted, "u": x,
                    "neg": x >> 6, "inc": ((x + 1) & 127) >> 6,
                    "inv": ((128 - x) & 127) >> 6, "cast": x >> 6, "ext": x >> 6
                }
            })
        })
        .collect();
    fs::write(
        work.0.join("input.json"),
        serde_json::to_vec(&stimulus).unwrap(),
    )
    .unwrap();
    let sylc = || {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_sylc"));
        cmd.current_dir(&work.0);
        cmd
    };
    run(
        sylc().args([
            "sim",
            "design.syl",
            "--top",
            "Top",
            "--stimulus",
            "input.json",
        ]),
        "simulate signed map results",
    );
    run(
        sylc().args(["emit", "design.syl", "--out", "design.sv"]),
        "emit signed map results",
    );
    if tool_available("verilator") {
        run(
            Command::new("verilator").current_dir(&work.0).args([
                "--lint-only",
                "--sv",
                "--top-module",
                "Top",
                "design.sv",
            ]),
            "lint signed map results",
        );
    }
    if !tool_available("iverilog") {
        return;
    }
    fs::write(
        work.0.join("bench.sv"),
        r#"module bench;
        bit [9:0] a, b;
        wire [8:0] y, z, u;
        wire [6:0] s;
        wire neg, inc, inv, cast, ext;
        bit [6:0] increment, opposite;
        Top dut(.*);
        initial begin
            for (int i = 0; i < 128; i++) begin
                a = {2'b10, i[6:0], 1'b1}; b = a; #1;
                increment = i[6:0] + 7'd1; opposite = -i[6:0];
                if (y !== {{2{i[6]}}, i[6:0]} || z !== y ||
                    s !== {i[6],i[6:1]} || u !== {2'b00,i[6:0]} ||
                    neg !== i[6] || cast !== i[6] || ext !== i[6] ||
                    inc !== increment[6] || inv !== opposite[6])
                    $fatal(1, "signed map result at vector %0d", i);
            end
            $finish;
        end
    endmodule"#,
    )
    .unwrap();
    run(
        Command::new("iverilog").current_dir(&work.0).args([
            "-g2012",
            "-s",
            "bench",
            "-o",
            "rtl",
            "design.sv",
            "bench.sv",
        ]),
        "compile signed map results",
    );
    run(
        Command::new("vvp").current_dir(&work.0).arg("rtl"),
        "run signed map results",
    );
}
