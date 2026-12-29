use std::{fs, process::Command};

#[path = "support/simulation_dir_test.rs"]
mod simulation_dir;
use simulation_dir::{SimulationDir, run, tool_available};

// The concrete bundle T deliberately shadows the spelling of the open
// parameter. Formatting must follow the resolved type, including inplace.
const SOURCE: &str = r#"
    bundle T { first:Bit, second:UInt<8> }
    bundle U { other:UInt<8> }
    enum Color { Red, Green, Blue }
    bundle Packet<P> { flag:Bit, data:P }
    interface Stream<P> { payload:P view tap { in payload } }

    cell Inspect<T>(clk:in Clock, x:in T) {
        log("sample {x:#x} {x:#X} {x:#b} {x:s} {x:d} {:u}", x)
    }
    cell Wide<T>(clk:in Clock, data:in T) {
        log("sample {data:#x} {data:s} {data:u}")
    }
    cell Forward<U>(clk:in Clock, x:in U) {
        inplace Inspect<U>(clk:clk, x:x)
    }
    cell Watch<T>(clk:in Clock, stream:in Stream<T>.tap, ok:in Bit) {
        log("sample {stream.payload:#06x}")
        assert(ok, "bad {stream.payload:#x} {0:b}", stream.payload)
    }
    cell Report<T>(clk:in Clock, pkt:in Packet<T>) {
        log("sample {pkt:#x} {pkt.data:#x}")
    }
    cell Top(clk:in Clock, a:in T, b:in Color, c:in SInt<7>,
             stream:in Stream<UInt<9>>.tap, pkt:in Packet<T>, wide:in Bits<65>, ok:in Bit) {
        place Wide<Bits<65>>(clk:clk, data:wide)
        place Inspect<T>(clk:clk, x:a)
        inplace Inspect<T>(clk:clk, x:a)
        place Forward<Color>(clk:clk, x:b)
        place Inspect<SInt<7>>(clk:clk, x:c)
        place Watch<UInt<9>>(clk:clk, stream:stream, ok:ok)
        place Report<T>(clk:clk, pkt:pkt)
        inplace Report<T>(clk:clk, pkt:pkt)
    }
"#;

fn samples(text: &str) -> Vec<&str> {
    let mut values: Vec<_> = text
        .lines()
        .filter_map(|line| line.split_once("sample ").map(|(_, value)| value))
        .collect();
    // The order of simultaneous displays in distinct modules is unspecified.
    values.sort_unstable();
    values
}

#[test]
fn packed_messages_match_native_and_four_state_rtl_for_place_and_inplace() {
    let work = SimulationDir::new("generic_format");
    let write = |name: &str, data: &str| fs::write(work.0.join(name), data).unwrap();
    write("design.syl", SOURCE);
    write(
        "input.json",
        r#"[
           {"drive":{"wide":"10000000000000000000000000000000000000000000000000000000000000001","a":298,"b":2,"c":125,"stream_payload":42,"pkt":785,"ok":1},"clocks":["clk"]},
           {"drive":{"a":"zzzzzzzzz","b":"xx","c":"1xz0101","stream_payload":313,"ok":0},"clocks":["clk"]}
        ]"#,
    );
    let sylc = || {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_sylc"));
        cmd.current_dir(&work.0);
        cmd
    };
    let native = sylc()
        .args([
            "sim",
            "design.syl",
            "--top",
            "Top",
            "--stimulus",
            "input.json",
        ])
        .output()
        .unwrap();
    assert_eq!(native.status.code(), Some(1), "{native:?}");
    let fault = "bad 0x139 100111001";
    assert!(
        String::from_utf8_lossy(&native.stderr).contains(fault),
        "{native:?}"
    );
    let stdout = String::from_utf8(native.stdout).unwrap();
    let values = samples(&stdout);
    let mut expected = [
        "0x12a 0X12A 0b100101010 -214 298 298",
        "0x12a 0X12A 0b100101010 -214 298 298",
        "0x2 0X2 0b10 -2 2 2",
        "0x7d 0X7D 0b1111101 -3 125 125",
        "0x10000000000000001 -18446744073709551615 18446744073709551617",
        "0x002a",
        "{ flag: 0x1, data: 0x111 } 0x111",
        "{ flag: 0x1, data: 0x111 } 0x111",
        "0xzzz 0XZZZ 0bzzzzzzzzz zzzzzzzzz zzzzzzzzz zzzzzzzzz",
        "0xzzz 0XZZZ 0bzzzzzzzzz zzzzzzzzz zzzzzzzzz zzzzzzzzz",
        "0xx 0XX 0bxx xx xx xx",
        "0xx5 0XX5 0b1xz0101 1xz0101 1xz0101 1xz0101",
        "0x10000000000000001 -18446744073709551615 18446744073709551617",
        "0x0139",
        "{ flag: 0x1, data: 0x111 } 0x111",
        "{ flag: 0x1, data: 0x111 } 0x111",
    ];
    expected.sort_unstable();
    assert_eq!(values, expected);
    run(
        sylc().args(["emit", "design.syl", "--out", "design.sv"]),
        "emit packed messages",
    );
    if !tool_available("iverilog") {
        return;
    }
    write(
        "bench.sv",
        r#"module bench;
            bit clk = 0;
            logic [8:0] a, stream_payload;
            logic [1:0] b;
            logic [6:0] c;
            logic [9:0] pkt;
            logic [64:0] wide;
            logic ok;
            Top dut(.*);
            initial begin
                wide = 65'h10000000000000001;
                a = 298; b = 2; c = 125; stream_payload = 42; pkt = 785; ok = 1;
                #1; clk = 1; #1; clk = 0; #1;
                a = 'z; b = 'x; c = 7'b1xz0101; stream_payload = 313; ok = 0;
                #1; clk = 1; #1; clk = 0; #1; $finish;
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
    let rtl = run(
        Command::new("vvp").current_dir(&work.0).arg("rtl"),
        "Icarus run",
    );
    let text = String::from_utf8(rtl.stdout).unwrap();
    assert_eq!(samples(&text), values);
    assert!(text.contains(fault), "{text}");
}
