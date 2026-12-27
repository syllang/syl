use std::{fs, process::Command};

#[path = "support/simulation_dir_test.rs"]
mod simulation_dir;
use simulation_dir::{SimulationDir, run, tool_available};

#[test]
fn hardware_lets_keep_packed_layout_sign_and_literal_width() {
    let work = SimulationDir::new("packed_alias");
    fs::write(
        work.0.join("design.syl"),
        r#"
bundle Word<T> { tag:Bit, data:T, tail:UInt<2> }
map identity<T>(w:Word<T>) -> Word<T> = w
cell Relay<T>(x:in T, y:out T) {y:=x}
cell Fill<T>(y:out T) { let fill:T = zero() place Relay<T>(x:fill,y:y) }
cell Top(a:in [2] Word<SInt<5>>, i:in Bit,
    data:out SInt<8>, shifted:out SInt<5>, mapped:out SInt<8>,
    stored:out SInt<8>, pos:out SInt<8>, neg:out SInt<8>,
    zeros:out SInt<5>, high:out SInt<5>, cleared:out UInt<9>) {
    let lanes = a
    let lane = lanes[i]
    let copy = (lane)
    let item = copy.data
    data := resize<8>(item)
    shifted := item >> 1
    let echoed = identity<SInt<5>>(lane)
    let other = echoed.data
    mapped := resize<8>(other)
    mem slots:[2]Word<SInt<5>> = [0x0d,0xfb]
    let word = slots[i]
    let memory_data = word.data
    stored := resize<8>(memory_data)
    let positive:SInt<3> = 3
    let negative:SInt<3> = -2
    pos := resize<8>(positive)
    neg := resize<8>(negative)
    let clear:[2]Word<SInt<5>> = zero()
    zeros := clear[1].data
    let floating:Word<SInt<5>> = z()
    high := floating.data
    place Fill<UInt<9>>(y:cleared)
}
"#,
    )
    .unwrap();
    let mut stimulus = Vec::new();
    for lane in 0..2 {
        for x in 0..32u32 {
            let lo = 0x81 | (x << 2);
            let hi = lo ^ 255;
            let payload = if lane == 0 { x } else { x ^ 31 };
            let signed = if payload & 16 == 0 {
                payload
            } else {
                payload | 224
            };
            let shifted = (payload >> 1) | (payload & 16);
            stimulus.push(serde_json::json!({
                "drive": {"a": (hi << 8) | lo, "i": lane},
                "expect": {
                    "data": signed, "shifted": shifted, "mapped": signed,
                    "stored": if lane == 0 {3} else {254}, "pos":3, "neg":254,
                    "zeros":0, "high":"zzzzz", "cleared":0
                }
            }));
        }
    }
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
        "simulate typed aliases",
    );
    run(
        sylc().args(["emit", "design.syl", "--out", "design.sv"]),
        "emit typed aliases",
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
            "check alias widths",
        );
    }
    if !tool_available("iverilog") {
        return;
    }
    fs::write(
        work.0.join("bench.sv"),
        r#"module bench;
        bit [15:0] a;
        bit i;
        wire [7:0] data, mapped, stored, pos, neg;
        wire [4:0] shifted, zeros, high;
        wire [8:0] cleared;
        Top dut(.*);
        initial begin
            for (int n = 0; n < 64; n++) begin
                i = n[5];
                a[7:0] = {1'b1, n[4:0], 2'b01};
                a[15:8] = ~a[7:0];
                #1;
                if (data !== (i ? {{3{a[14]}},a[14:10]} : {{3{a[6]}},a[6:2]}) ||
                    mapped !== data || shifted !== data[5:1] ||
                    stored !== (i ? 8'hfe : 8'd3) ||
                    pos !== 8'd3 || neg !== 8'hfe || zeros !== 0 ||
                    high !== 5'bzzzzz || cleared !== 0)
                    $fatal(1,"alias vector %0d",n);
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
        "compile typed aliases",
    );
    run(
        Command::new("vvp").current_dir(&work.0).arg("rtl"),
        "run typed aliases",
    );
}
