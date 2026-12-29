use super::{Command, Scratch, available, emit, fs, success};

fn check_rtl(directory: &Scratch, top: &str, extra: &str) {
    if available("verilator", "--version") {
        success(
            Command::new("verilator")
                .args(["--lint-only", "--sv", "--top-module", top, "design.sv"])
                .current_dir(&directory.0)
                .output()
                .unwrap(),
        );
    }
    if available("yosys", "-V") {
        success(
            Command::new("yosys")
                .args([
                    "-q",
                    "-p",
                    &format!(
                        "read_verilog -sv design.sv; {extra} hierarchy -check -top {top}; synth -top {top}; check -assert; write_json design.json"
                    ),
                ])
                .current_dir(&directory.0)
                .output()
                .unwrap(),
        );
    }
}

#[test]
fn keyword_ports_and_extern_bindings_preserve_raw_identifiers() {
    let sv = emit(
        r#"
        extern cell primitive<type: nat>(input: in UInt<type>, output: out UInt<type>)
        cell module<parameter: nat = 4,>(input: in UInt<parameter>, output: out UInt<parameter>) {
            signal wire: UInt<parameter> := input
            signal syl_wire: UInt<parameter> := wire
            let device = place primitive<parameter>(input: syl_wire, output: output)
        }
        "#,
    );
    // The existing portable module name is stable. Extern names are an ABI.
    for spelling in [
        "module syl_module",
        r"input [(\parameter )-1:0] \input ,",
        r"assign syl_wire = \wire ;",
        r"\primitive #(.\type (\parameter )) device_inst",
        r".\input (syl_wire)",
        r".\output (\output )",
    ] {
        assert!(sv.contains(spelling), "missing {spelling}\n{sv}");
    }
    assert!(sv.lines().all(|line| !line.ends_with(' ')), "{sv}");
    let rtl = r#"
        module \primitive #(parameter \type = 1)(
            input [(\type )-1:0] \input ,
            output [(\type )-1:0] \output
        );
            assign \output = ~\input ;
        endmodule
    "#;
    let dir = Scratch::new();
    dir.write("design.sv", &format!("{rtl}\n{sv}"));
    check_rtl(&dir, "syl_module", "chparam -set parameter 7 syl_module;");
    if available("yosys", "-V") {
        let json = fs::read(dir.0.join("design.json")).unwrap();
        let design: serde_json::Value = serde_json::from_slice(&json).unwrap();
        let ports = &design["modules"]["syl_module"]["ports"];
        for port in ["input", "output"] {
            assert_eq!(ports[port]["bits"].as_array().unwrap().len(), 7);
        }
    }

    if available("iverilog", "-V") && available("vvp", "-V") {
        dir.write(
            "bench.sv",
            r#"
            module bench;
                reg [6:0] a;
                wire [6:0] b;
                syl_module #(.\parameter (7)) dut(.\input (a), .\output (b));
                initial begin
                    for (integer i = 0; i < 128; i = i + 1) begin
                        a = i[6:0];
                        #1;
                        if (b !== ~a) $fatal(1, "bad result for input %0d", i);
                    end
                end
            endmodule
            "#,
        );
        for (program, args) in [
            (
                "iverilog",
                &[
                    "-g2012",
                    "-s",
                    "bench",
                    "-o",
                    "sim",
                    "design.sv",
                    "bench.sv",
                ][..],
            ),
            ("vvp", &["sim"][..]),
        ] {
            success(
                Command::new(program)
                    .args(args)
                    .current_dir(&dir.0)
                    .output()
                    .unwrap(),
            );
        }
    }
}

#[test]
fn keyword_controls_memories_and_generated_slices_are_linkable() {
    for (top, source) in [
        (
            "Pipe",
            r#"
        cell Pipe<localparam: nat = 4, parameter: nat = localparam + 4, D: Domain>(
            input: in UInt<parameter>, wire: in Bit, begin: in Clock<D>,
            end: in Reset<D>, output: out UInt<parameter>,
        ) {
            reg logic: UInt<parameter> reset(end, 0)
            next logic := select priority {
                wire => input,
                default => logic,
            }
            output := logic
        }
        "#,
        ),
        (
            "Mem",
            r#"
        cell Mem<parameter: nat = 4,>(clk: in Clock, input: in UInt<2>, d: in UInt<8>) -> output: UInt<8> {
            mem table: [parameter] UInt<8>
            mem_write(table, clk, 1, input, d)
            mem_read_sync(table, clk, 1, input, output)
        }
        "#,
        ),
        (
            "Top",
            r#"
        cell Leaf<type: nat = 3,>(input: in UInt<type>, output: out UInt<type>) { output := input }
        cell Top<parameter: nat = 5, logic: nat = 3,>(
            input: in [parameter] UInt<logic>, output: out [parameter] UInt<logic>,
        ) {
            let lanes = for genvar in 0..parameter {
                place Leaf<logic>(input: input[genvar], output: output[genvar])
            }
        }
        "#,
        ),
    ] {
        let sv = emit(source);
        assert!(sv.contains(r"\input") && sv.contains(r"\output"), "{sv}");
        let dir = Scratch::new();
        dir.write("design.sv", &sv);
        check_rtl(&dir, top, "");
    }
}

#[test]
fn initialized_and_masked_memories_use_the_same_escaped_names() {
    let rom = emit(
        r#"
        cell Rom(input: in UInt<1>) -> output: UInt<8> {
            mem table: [2] UInt<8> = [32, 63]
            output := mem_read_comb(table, input)
        }
    "#,
    );
    assert!(rom.contains(r"\table [0] = 32;"), "{rom}");
    let masked = emit(
        r#"
        cell Masked<parameter: nat = 32, logic: nat = 4,>(
            clk: in Clock, input: in UInt<parameter>, wire: in Bits<logic>,
        ) {
            mem table: [8] UInt<parameter>
            mem_write_masked(table, clk, 1, wire, 0, input)
        }
    "#,
    );
    assert!(masked.contains(r"syl$lane < (\logic )"), "{masked}");
    assert!(masked.contains(r"\table [0]"), "{masked}");
    assert!(masked.contains(r"\input [syl$lane"), "{masked}");
    let dir = Scratch::new();
    dir.write("design.sv", &format!("{rom}\n{masked}"));
    check_rtl(&dir, "Rom", "");
    let image = emit(
        r#"
        cell Image(input: in UInt<1>) -> output: UInt<8> {
            @mem_init_file("input.hex") mem table: [2] UInt<8>
            output := mem_read_comb(table, input)
        }
    "#,
    );
    assert!(
        image.contains(r#"$readmemh("input.hex", \table );"#),
        "{image}"
    );
}

#[test]
fn generated_instances_and_both_conditional_labels_leave_user_names_intact() {
    let sv = emit(include_str!("../support/generated_names_test.syl"));
    for spelling in [
        "input device_inst_0",
        "wire device_inst;",
        "wire device_inst_1;",
        " device_inst_2 (",
        "input outer_device_inst",
        " outer_device_inst_0 (",
        "input gen_if_0_else",
        "begin : gen_if_1\n",
        "begin : gen_if_1_else\n",
    ] {
        assert!(sv.contains(spelling), "missing {spelling}\n{sv}");
    }
    let dir = Scratch::new();
    dir.write("design.sv", &sv);
    check_rtl(&dir, "Top", "chparam -set E 0 Top;");
}
