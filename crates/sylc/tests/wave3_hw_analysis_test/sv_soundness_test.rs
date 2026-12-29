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
        "assign y = (v[3] ^ b[3]);",
        "syl$index0[5:2]",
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

fn check_top_sv(sv: &str) -> Scratch {
    let dir = Scratch::new();
    dir.write("top.sv", sv);
    for (program, args) in [
        ("verilator", &["--lint-only", "--sv", "top.sv"][..]),
        ("iverilog", &["-g2012", "-tnull", "top.sv"][..]),
        (
            "yosys",
            &[
                "-q",
                "-p",
                "read_verilog -sv top.sv; hierarchy -check -top Top; proc; opt; check -assert",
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
    dir
}

#[test]
fn unary_complement_arithmetic_and_memory_word_indices_compile_at_operand_width() {
    let source="cell Top(clk:in Clock,x:in UInt<8>,i:in Bit,word:out UInt<8>,inverted_zero:out Bit,bit3:out Bit,sum:out Bit,q:out Bit,neg:out UInt<2>){
        mem m:[2]UInt<8> mem_write(m,clk,1,0,x)
        word:=not x inverted_zero:=(not x) eq 0 bit3:=m[0][3] sum:=(x+1)[3]
        signal v:UInt<2> v[0]:=i v[1]:=(not v)[0] neg:=v
        mem t:[2]Bit mem_write(t,clk,1,0,i) mem_read_sync(t,clk,1,0,q)
        signal t_rd_0:Bit:=i }";
    let sv = emit(source);
    for pattern in [
        "(~x)",
        "assign v[1] = $unsigned((~v[0]));",
        "wire [1:0] v /* verilator split_var */;",
        "wire [7:0] syl$index0",
        "$bits(x)",
        "reg t_rd_1;",
        "wire t_rd_0;",
    ] {
        assert!(sv.contains(pattern), "{pattern}\n{sv}");
    }
    assert!(!sv.contains("(~v)") && !sv.contains("$bits(v)"), "{sv}");
    assert_eq!(sv, emit(&format!("// shift source locations\n{source}")));
    let dir = check_top_sv(&sv);
    if available("iverilog") && available("vvp") {
        dir.write("bench.sv","module bench; logic clk=0, i=0; logic [7:0] x=8'h0f; wire [7:0] word; wire inverted_zero,bit3,sum,q; wire [1:0] neg; Top dut(.*);
        initial begin #1; clk=1; #1; if({word,bit3,sum,neg}!==12'hf0a) $fatal; i=1; x=7; #1; if({word,bit3,sum,neg}!==12'hf8d) $fatal; x=255; #1; if(inverted_zero!==1) $fatal; end endmodule");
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
fn bitwise_selects_reach_vector_operands_and_preserve_arithmetic_widths() {
    let sv = emit(
        "cell Top(a:in UInt<8>,b:in UInt<8>,idx:in UInt<3>,i:in Bit,
                  sel:out Bit,part:out UInt<4>,sum:out Bit,scalar:out Bit,masked:out Bit,nested:out Bit){
            sel:=(a xor b)[idx]
            part:=(not ((a and b) or a))[5:2]
            sum:=(not (a+1))[3]
            scalar:=(not i)[0]
            masked:=(a and 1)[3]
            nested:=(not (a[0] xor b[0]))[0]
        }",
    );
    for pattern in [
        "assign sel = (a[idx] ^ b[idx]);",
        "assign part = $unsigned((~((a[5:2] & b[5:2]) | a[5:2])));",
        "assign sum = $unsigned((~syl$index0[3]));",
        "assign syl$index0 = (a + 1);",
        "= (a & 1);",
        "wire [0:0] syl$index",
    ] {
        assert!(sv.contains(pattern), "{pattern}\n{sv}");
    }
    assert!(!sv.contains("split_var"), "{sv}");
    check_top_sv(&sv);
}

#[test]
fn xor_feedback_between_distinct_bits_reads_only_the_selected_operands() {
    let sv = emit(
        "cell Top(a:in UInt<2>,i:in Bit)->y:UInt<2>{
             signal v:UInt<2> v[0]:=i v[1]:=(v xor a)[0] y:=v
        }",
    );
    assert!(sv.contains("assign v[1] = (v[0] ^ a[0]);"), "{sv}");
    assert!(!sv.contains("syl$index"), "{sv}");
    check_top_sv(&sv);
}

#[test]
fn dependent_instance_defaults_and_local_constants_have_concrete_widths() {
    for op in ["place", "inplace"] {
        let sv=emit(&format!("cell C<W:nat=8,V:nat=W,>(x:in UInt<V>)->z:UInt<V>{{z:=x}}
            cell Top(x:in UInt<4>)->y:UInt<4>{{const K:nat=3 const N:nat=K+1 signal w:UInt<N>:=x let v={op} C<4>(w) y:=v}}"));
        assert!(
            sv.contains("wire [3:0] w;") && sv.contains("wire [3:0] v;"),
            "{sv}"
        );
    }
}

#[test]
fn check_and_emit_reject_an_invalid_concrete_place_even_when_its_template_is_generic() {
    let dir = Scratch::new();
    for (depth, ok) in [(0, false), (6, false), (8, true)] {
        dir.write(
            "top.syl",
            &format!(
                r#"cell Fifo<T,DEPTH:nat,ADDR_W:nat>(){{
            if DEPTH < 1 {{compile_error("empty fifo")}}
            if DEPTH < (1 << ADDR_W) {{compile_error("undersized fifo")}}
        }} cell Top(){{place Fifo<UInt<8>,{depth},3>()}}"#
            ),
        );
        for mode in ["check", "emit"] {
            let mut cmd = Command::new(env!("CARGO_BIN_EXE_sylc"));
            cmd.current_dir(&dir.0).args([mode, "top.syl"]);
            if mode == "emit" {
                cmd.args(["--out", "top.sv"]);
            }
            let result = cmd.output().unwrap();
            assert_eq!(result.status.success(), ok, "{mode} {depth} {result:?}");
            if !ok {
                let error = String::from_utf8_lossy(&result.stderr);
                assert!(
                    error.contains("E_MIDDLE_COMPILE_ERROR") && error.contains("fifo"),
                    "{error}"
                );
                assert!(!dir.0.join("top.sv").exists());
            }
        }
    }
}

#[test]
fn constant_bitwise_results_reach_the_backend() {
    let sv = emit("cell Top()->y:UInt<4>{const K:nat=4 or 1 const N:nat=K xor 3 y:=N}");
    assert!(sv.contains("assign y = 6;"), "{sv}");
}

#[test]
fn signed_decimal_operands_use_their_peers_width_in_cells_and_maps() {
    let sv = emit(
        r#"
map below(x:SInt<8>) -> Bit = x <= -1
cell Top(x:in SInt<8>, y:in SInt<80>, neg:out Bit, cmp:out Bit,
         reverse:out Bit, wrapped:out Bit, wide:out Bit, quotient:out SInt<8>) {
    neg := x < 0
    cmp := below(x)
    reverse := -1 eq x
    wrapped := (x + 1) < 0
    wide := y < -0x4_0000_0000_0000_0000
    quotient := x / -2
}
"#,
    );
    assert!(sv.contains("$signed((8)'(0))"), "{sv}");
    assert!(sv.contains("$signed((8)'(1))"), "{sv}");
    assert!(sv.contains("-(80)'({"), "{sv}");
    check_top_sv(&sv);
}

#[test]
fn wide_integer_operands_keep_the_hardware_width() {
    let sv = emit(
        r#"
map page(x:UInt<32>) -> UInt<32> = 0xffff_f000 and x
cell Top(x:in UInt<32>, a:in UInt<33>, w:in UInt<128>, y:out UInt<32>, z:out UInt<32>, b:out Bit,
         high:out Bit, mask:out UInt<32>) {
    y:=x and 0xffff_f000
    z:=page(x)
    mask:=0xffff_f000
    b:=a > 0x1_0000_0000
    high:=w > 0x1_0000_0000_0000_0000
}
"#,
    );
    for part in [
        "assign y = (x & (32)'(33'sd4294963200));",
        "assign z = ((32)'(33'sd4294963200) & x);",
        "assign mask = (32)'(33'sd4294963200);",
        "assign b = (a > (33)'(34'sd4294967296));",
        "assign high = (w > (128)'(",
    ] {
        assert!(sv.contains(part), "{part}\n{sv}");
    }
    check_top_sv(&sv);
}

#[test]
fn packed_aggregate_literals_use_each_declared_field_width() {
    let sv = emit(
        r#"
enum Kind: UInt<3> { Ok=0, Bad=1 }
@layout(packed)
bundle Fault<W:nat> { code: Kind, address: UInt<W>, }
map make_fault<W:nat>(x:UInt<W>) -> Fault<W> =
    Fault<W> { code: Kind.Bad, address: 0, }
map fault_from_value<N:nat>(x: UInt<N>) -> Fault<N> = make_fault<N>(x)
cell Top(x:in UInt<32>, fault:out Fault<32>, mapped:out Fault<32>) {
    fault:=Fault<32> {code: Kind.Bad, address: 0, }
    mapped:=fault_from_value<32>(x)
}
"#,
    );
    for target in ["fault", "mapped"] {
        let expected = format!("assign {target} = {{(3)'(1), (32)'(0)}};");
        assert!(sv.contains(&expected), "{expected}\n{sv}");
    }
    check_top_sv(&sv);
}

#[test]
fn unselected_specializations_keep_their_generate_time_assertions() {
    for branch in [
        r#"inplace Guard<0>()"#,
        r#"if true {compile_error("bad width")}"#,
    ] {
        let sv = emit(&format!(
            r#"
cell Guard<W:nat>() {{ if W == 0 {{ compile_error("bad width") }} }}
cell Outer<ACTIVE:bool>() {{ if ACTIVE {{ {branch} }} }}
cell Top() {{ place Outer<false>() }}
"#
        ));
        let outer = sv
            .split("module Outer")
            .nth(1)
            .unwrap()
            .split("endmodule")
            .next()
            .unwrap();
        assert!(
            outer.contains("generate") && outer.contains(r#"$error("bad width")"#),
            "{sv}"
        );
    }
}

#[test]
fn mutable_generic_arguments_capture_the_value_at_each_call() {
    let source = r#"
cell Guard<I:nat, ACTIVE:bool>() -> value:Bit {
    if ACTIVE && I == 0 {compile_error("zero")}
    if I == 1 { value:=1 } else { value:=0 }
}
cell Wrapper<N:nat=2, E:bool=true>() -> y:Bit {
    var active:bool=false
    var width:nat=0
    place Guard<width,active>()
    width=N
    if E { width=width-1 active=true }
    let pass = place Guard<width,active>()
    width=width+1
    signal again:Bit := inplace Guard<width,active>()
    signal width_0:Bit:=0
    y:=pass and not again and not width_0
}
cell Top() -> y:Bit { let p=place Wrapper<2,true>() y:=p }
"#;
    let sv = emit(source);
    for fragment in [
        "localparam width =",
        "localparam active =",
        ".I(width)",
        "wire width_0;",
        "localparam width_1 =",
        "(width_1 == 1)",
    ] {
        assert!(sv.contains(fragment), "{fragment}\n{sv}");
    }
    let dir = check_top_sv(&sv);
    dir.write("top.syl", source);
    dir.write("input.json", r#"[{"drive":{},"expect":{"y":1}}]"#);
    success(
        Command::new(env!("CARGO_BIN_EXE_sylc"))
            .current_dir(&dir.0)
            .args([
                "sim",
                "--no-std",
                "--top",
                "Top",
                "--stimulus",
                "input.json",
                "top.syl",
            ])
            .output()
            .unwrap(),
    );
}
