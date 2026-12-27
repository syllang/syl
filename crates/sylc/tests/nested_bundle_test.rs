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
