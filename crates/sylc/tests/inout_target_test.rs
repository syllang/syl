use packed::simulation_dir as io;
#[path = "support/packed_test.rs"]
mod packed;
use serde_json::json;

#[test]
fn a_moving_drive_releases_the_old_pin_and_never_claims_an_unknown_lane() {
    packed::verify(
        "cell Top(q:inout [2]Bit, i:in Bit) { q[i] := 0 }",
        &[
            json!({"drive":{"q":"zz","i":0},"expect":{"q":"z0"}}),
            json!({"drive":{"i":1},"expect":{"q":"0z"}}),
            json!({"drive":{"q":"11"},"expect":{"q":"x1"}}),
            json!({"drive":{"i":0},"expect":{"q":"1x"}}),
            json!({"drive":{"i":"x"},"expect":{"q":"11"}}),
            json!({"drive":{"q":"zz","i":"z"},"expect":{"q":"zz"}}),
        ],
        r#"module bench;
            reg i;
            reg [1:0] pins;
            wire [1:0] q;
            assign q = pins;
            Top dut(.*);
            task check(input [1:0] expected);
                #1; if (q !== expected) $fatal(1, "i=%b pins=%b q=%b", i, pins, q);
            endtask
            initial begin
                pins='z; i=0; check(2'bz0);
                i=1; check(2'b0z);
                pins='1; check(2'bx1);
                i=0; check(2'b1x);
                i='x; check(2'b11);
                pins='z; i='z; check(2'bzz);
                $finish;
            end
        endmodule"#,
    );
}

#[test]
fn nested_drivers_respect_the_owning_lane_enable_and_external_contention() {
    let mut vectors = vec![];
    for lane in 0..8 {
        for (en, d, external, expected) in [(1, 1, 'z', '1'), (1, 0, '1', 'x'), (0, 1, '0', '0')] {
            let pins: String = std::iter::repeat_n(external, 8).collect();
            let mut resolved = pins.clone();
            resolved.replace_range(7 - lane..8 - lane, &expected.to_string());
            vectors.push(json!({
                "drive":{"q":pins, "i":lane/4, "j":lane%4, "d":d, "en":en},
                "expect":{"q":resolved,"y":resolved}
            }));
        }
    }
    vectors.push(
        json!({"drive":{"q":"zzzzzzzz","en":1,"j":"x0"},"expect":{"q":"zzzzzzzz","y":"zzzzzzzz"}}),
    );
    packed::verify(
        r#"cell Top(q:inout [2]UInt<4>, i:in Bit, j:in UInt<2>, d:in Bit, en:in Bit) -> y:[2]UInt<4> {
            q[i][j] := select priority { en => d, default => z<Bit>(), }
            y := q
        }"#,
        &vectors,
        r#"module bench;
            reg i, en, d;
            reg [1:0] j;
            reg [7:0] pins, expected;
            wire [7:0] q, y;
            assign q = pins;
            Top dut(.*);
            task check;
                #1; if (q !== expected || y !== expected)
                    $fatal(1, "lane=%b%b en=%b d=%b q=%b y=%b", i, j, en, d, q, y);
            endtask
            initial begin
                for (integer n=0; n<8; n++) begin
                    i=n[2]; j=n[1:0];
                    en=1; d=1; pins='z; expected=pins; expected[n]=1; check();
                    d=0; pins='1; expected=pins; expected[n]='x; check();
                    en=0; d=1; pins='0; expected=pins; check();
                end
                pins='z; en=1; j=2'bx0; expected='z; check();
                $finish;
            end
        endmodule"#,
    );
}

#[test]
fn placed_and_inlined_outputs_keep_the_whole_word_and_static_pin_alias() {
    for kind in ["place", "inplace"] {
        let source = format!(
            "cell Pin(p:inout Bit,v:in Bit) {{ p := v }}
             cell Drive(p:out UInt<3>, v:in UInt<3>) {{ p := v }}
             cell Top(q:inout [2]UInt<3>, pins:inout [2]Bit, i:in Bit, v:in UInt<3>) {{
                 {kind} Drive(p:q[i],v:v)
                 place Pin(p:pins[1],v:i)
                 pins[0] := 0
             }}"
        );
        packed::verify(
            &source,
            &[
                json!({"drive":{"i":0,"v":5,"q":"zzzzzz","pins":"zz"},"expect":{"q":"zzz101","pins":"00"}}),
                json!({"drive":{"i":1,"v":3},"expect":{"q":"011zzz","pins":"10"}}),
                json!({"drive":{"i":"x"},"expect":{"q":"zzzzzz","pins":"x0"}}),
            ],
            r#"module bench;
                reg i;
                reg [2:0] v;
                wire [5:0] q;
                wire [1:0] pins;
                Top dut(.*);
                initial begin
                    i=0; v=5; #1; if (q !== 6'bzzz101 || pins !== 2'b00) $fatal;
                    i=1; v=3; #1; if (q !== 6'b011zzz || pins !== 2'b10) $fatal;
                    i='x; #1; if (q !== 6'bzzzzzz || pins !== 2'bx0) $fatal;
                    $finish;
                end
            endmodule"#,
        );
    }
}

#[test]
fn dynamic_pin_links_and_excessive_decoders_fail_before_emission() {
    packed::reject(
        "cell Pin(p:inout Bit) { p := 0 }
         cell Top(q:inout [2]Bit, i:in Bit) { place Pin(p:q[i]) }",
        "E_MIDDLE_DYNAMIC_INOUT_CONNECTION",
    );
    packed::reject(
        "cell Top(q:inout [1048576]Bit, i:in UInt<20>) { q[i] := 0 }",
        "E_MIDDLE_INOUT_DECODE_LIMIT",
    );
}

#[test]
fn synthesis_preserves_independent_lane_and_output_enables() {
    use std::{fs, process::Command};

    if !io::tool_available("yosys") {
        return;
    }
    let work = io::SimulationDir::new("inout_synthesis");
    fs::write(
        work.0.join("design.syl"),
        "cell Top(q:inout [2]Bit, i:in Bit, en:in Bit, d:in Bit) {
            q[i] := select priority { en => d, default => z<Bit>(), }
        }",
    )
    .unwrap();
    io::run(
        Command::new(env!("CARGO_BIN_EXE_sylc"))
            .current_dir(&work.0)
            .args(["emit", "design.syl", "--out", "design.sv"]),
        "emit tri-state decoder",
    );
    io::run(
        Command::new("yosys").current_dir(&work.0).args([
            "-q",
            "-p",
            "read_verilog -sv design.sv; hierarchy -check -top Top;
             proc; flatten; tribuf -logic; opt; check -assert;
             write_verilog -noattr resolved.sv;
             synth -top Top -noabc; check -assert; select -assert-count 2 t:$_TBUF_",
        ]),
        "synthesize tri-state drivers",
    );
    if !io::tool_available("iverilog") {
        return;
    }
    fs::write(
        work.0.join("bench.sv"),
        r#"module bench;
        reg i, en, d;
        wire [1:0] q;
        reg [1:0] expected;
        Top dut(.*);
        initial begin
            for (integer n=0; n<8; n++) begin
                i=n[0]; en=n[1]; d=n[2];
                expected='z;
                if (en) expected[i]=d;
                #1; if (q !== expected) $fatal(1,"q=%b expected=%b",q,expected);
            end
            $finish;
        end
    endmodule"#,
    )
    .unwrap();
    io::run(
        Command::new("iverilog").current_dir(&work.0).args([
            "-g2012",
            "-s",
            "bench",
            "-o",
            "resolved",
            "resolved.sv",
            "bench.sv",
        ]),
        "compile resolved tri-state drivers",
    );
    io::run(
        Command::new("vvp").current_dir(&work.0).arg("resolved"),
        "exercise both enables after synthesis lowering",
    );
}
