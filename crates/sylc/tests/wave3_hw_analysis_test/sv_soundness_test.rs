use super::{Command, Scratch, emit, fs, success};

fn available(program: &str) -> bool {
    Command::new(program).arg("--version").output().is_ok()
}

#[test]
fn folded_widths_expression_selects_and_extern_linkage_compile() {
    let source = r#"
    fn sq(n:nat)->nat {n*n}
    const X:nat=7+1
    const Y:nat=sq(3)
    const F:string="fw.hex"
    extern cell Vendor<W:nat,INIT_FILE:string>(x:in UInt<W>)->y:UInt<W>
    cell Top<File:string="firmware.hex",>(a:in UInt<X>,b:in UInt<8>,clk:in Clock,rst:in Reset,y:out Bit,z:out UInt<4>,o:out UInt<Y>){
        const L:nat=2*4
        signal p:UInt<L>:=a
        let v=place Vendor<L,F>(x:p)
        y:=(v xor b)[3]
        z:=(a+b)[5:2]
        o:=12
        assert(a eq b,"error {:x}",a)
    }"#;
    let sv = emit(source);
    for part in [
        "input [7:0] a",
        "output [8:0] o",
        "wire [7:0] v",
        r#"parameter string File = "firmware.hex""#,
        r#".W(8), .INIT_FILE("fw.hex")"#,
        "syl$index0[3]",
        "syl$index1[5:2]",
    ] {
        assert!(sv.contains(part), "{part}\n{sv}");
    }
    for invalid in [
        "module Vendor",
        "File$nat",
        "add(",
        "mul(",
        "call(",
        "str(fw.hex)",
        ")[3]",
    ] {
        assert!(!sv.contains(invalid), "{sv}");
    }
    assert!(sv.rfind("  wire ").unwrap() < sv.find("  assign ").unwrap());
    let dir = Scratch::new();
    dir.write("top.sv", &sv);
    dir.write("vendor.sv",r#"module Vendor #(parameter W=1,parameter INIT_FILE="")(input [W-1:0] x,output [W-1:0] y);assign y=x;endmodule"#);
    for (program, args) in [
        (
            "verilator",
            &["--lint-only", "--sv", "top.sv", "vendor.sv"][..],
        ),
        ("iverilog", &["-g2012", "-tnull", "top.sv", "vendor.sv"][..]),
        (
            "yosys",
            &[
                "-q",
                "-p",
                "read_verilog -sv -DFORMAL -DSYNTHESIS vendor.sv top.sv; hierarchy -check -top Top; proc; async2sync; chformal -lower; select -assert-count 1 t:$assert; check -assert",
            ][..],
        ),
    ] {
        if available(program) {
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
fn synchronous_read_names_ignore_source_offsets() {
    let source = "cell Top(clk:in Clock,a:in UInt<2>,d:in UInt<8>)->y:UInt<8>{
        mem m:[4]UInt<8> mem_write(m,clk,1,a,d) mem_read_sync(m,clk,1,a,y) }";
    let sv = emit(source);
    assert!(sv.contains("m_rd_0"), "{sv}");
    assert!(sv.find("reg ").unwrap() < sv.find("always").unwrap());
    assert_eq!(sv, emit(&format!("// shifting every span\n{source}")));
}

#[test]
fn symbiyosys_sees_clocked_assertions_even_with_synthesis_defined() {
    for (condition, status) in [("a eq a", "PASS"), ("a eq b", "FAIL")] {
        let sv = emit(&format!(
            r#"cell Top(clk:in Clock,rst:in Reset,a:in Bit,b:in Bit){{assert({condition},"failed {{:x}}",a)}}"#
        ));
        let formal = sv
            .split_once("`ifdef FORMAL")
            .unwrap()
            .1
            .split_once("`else")
            .unwrap()
            .0;
        assert!(
            formal.contains("assert (") && formal.contains("rst"),
            "{sv}"
        );
        assert!(!formal.contains("string") && !formal.contains("$sformatf"));
        assert!(sv.contains("$error"));
        if !available("sby") || !available("yices-smt2") {
            continue;
        }
        let dir = Scratch::new();
        dir.write("top.sv", &sv);
        dir.write("proof.sby","[options]\nmode bmc\ndepth 4\n[engines]\nsmtbmc yices\n[script]\nread_verilog -sv -DFORMAL -DSYNTHESIS top.sv\nprep -top Top\n[files]\ntop.sv\n");
        let out = Command::new("sby")
            .args(["-f", "proof.sby"])
            .current_dir(&dir.0)
            .output()
            .unwrap();
        let actual = fs::read_to_string(dir.0.join("proof/status")).unwrap_or_default();
        assert_eq!(actual.split_whitespace().next(), Some(status), "{out:?}");
        assert_eq!(out.status.success(), status == "PASS", "{out:?}");
    }
}

#[test]
fn negative_pattern_comparisons_sign_extend_the_scrutinee() {
    let sv = emit(
        "map f(x:SInt<2>)->Bit=match x {-2=>1,-1=>0,0=>0,1=>1}
        cell Top(x:in SInt<2>,a:out Bit,b:out Bit) {a:=f(x) b:=match x {-2=>1,-1=>0,_=>1}}",
    );
    assert!(sv.contains("$signed(x)"), "{sv}");
    if available("iverilog") && available("vvp") {
        let dir = Scratch::new();
        dir.write("top.sv", &sv);
        dir.write("bench.sv","module bench; logic [1:0] x; wire a,b; Top dut(.*); initial begin x=2; #1; if({a,b}!==2'b11) $fatal; x=3; #1; if({a,b}!==2'b00) $fatal; end endmodule");
        success(
            Command::new("iverilog")
                .args(["-g2012", "-o", "sim", "top.sv", "bench.sv"])
                .current_dir(&dir.0)
                .output()
                .unwrap(),
        );
        success(
            Command::new("vvp")
                .arg("sim")
                .current_dir(&dir.0)
                .output()
                .unwrap(),
        );
    }
}

#[test]
fn function_widths_and_default_arguments_reach_instance_results() {
    let sv = emit(
        "fn sq(n:nat)->nat{n*n} const WIDTH:nat=sq(3)
        cell C<W:nat=9,>(x:in UInt<W>)->y:UInt<W>{y:=x}
        cell T(a:in UInt<WIDTH>)->y:UInt<9>{let u=place C(x:a) y:=u}",
    );
    assert!(sv.contains("wire [8:0] u;"), "{sv}");
}
