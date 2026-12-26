mod support;
use support::MiddleCompiler;
use syl_syntax::SourceParser;

fn emit(src: &str) -> String {
    let hw = MiddleCompiler::new()
        .compile_sources(&[src])
        .unwrap_or_else(|e| panic!("{src}\n{e}"));
    syl_emit::SystemVerilogBackend::new().emit(&hw).unwrap()
}
fn reject(src: &str, message: &str) {
    let result = MiddleCompiler::new().compile_sources(&[src]);
    let Err(e) = result else {
        panic!("accepted {src}")
    };
    assert!(e.contains(message), "{src}\nexpected {message}, got {e}");
}

#[test]
fn modern_literals_and_non_generic_interface_views() {
    let rtl = emit(
        "interface Bus { x:Bit view device{ in x } view host{ out x } }
    cell View(b:in Bus.device)->q:Bit { q:= b.x }
    cell Host(b:out Bus.host,x:in Bit){ b.x := x }
    cell L()->y:UInt<32>{const N:nat=0B10_10+0b101+0o12+0O12+0xFF_00+0Xaa+1_000_000; y:=N}",
    );
    assert!(rtl.contains("1065485"), "{rtl}");
    for n in [
        "0x",
        "0B",
        "0o",
        "_12",
        "0x_f",
        "0o7_",
        "0b1__1",
        "1__1",
        "1_",
        "0o8",
        "0b12",
        "0xG",
        "18446744073709551616",
    ] {
        let s = format!("const N:nat={n}");
        let errors = SourceParser::new(&s).parse_file().unwrap_err();
        assert!(
            errors
                .iter()
                .any(|e| e.code.as_deref() == Some("E_SYNTAX_INTEGER_LITERAL")),
            "{s}: {errors:?}"
        );
    }
}

#[test]
fn compile_time_math_in_functions_local_constants_and_type_arguments() {
    let rtl = emit(
        "fn f(x:nat) -> nat { return max(1,clog2(x)) }
        fn test(n:nat) -> bool { return not (clog2(n) != 3) }
        const D:nat = pow2(3)
        const A:nat = f(D)
        cell Calc(x:in UInt<A>)->y:UInt<max(1,clog2(D))>{
         const T:nat = min(8,pow2(4))
         if is_pow2(T) && test(T) && clog2(0)==0 && clog2(1)==0 { y := x } else { y := 0 }
        }",
    );
    assert!(
        rtl.contains("input [2:0] x")
            && rtl.contains("output [2:0] y")
            && rtl.contains("assign y = x;"),
        "{rtl}"
    );
    reject("const X:nat=pow2(64)", "pow2 exponent");
    reject("const X:nat=clog2(true)", "natural number");
    reject("const X:nat=max(3)", "positional");
    for w in [
        "min(2)",
        "pow2(64)",
        "clog2(1)",
        "clog2(true)",
        "is_pow2(1)",
    ] {
        reject(&format!("cell Bad(x:in UInt<{w}>){{}}"), "width");
    }
}

#[test]
fn packed_enum_and_nested_array_layout() {
    let src = "enum Flag { A, B }
        bundle Foo { f: Flag, a: [2] UInt<3>, b: Bit }
        bundle Pair { data:[2] Foo }
        fn get() -> nat { return bits_of<Pair>() }
        const F:nat=get()
        cell Pack(x:in Pair,q:out Bits<F>,r:out Pair){
            const W:nat=bits_of<Pair>()
            signal s:Bits<W> := pack(x)
            q:=s
            r:=unpack<Pair>(s)
        }";
    let rtl = emit(src);
    assert!(
        rtl.contains("output [15:0] q") && rtl.contains("wire [15:0] s"),
        "{rtl}"
    );
    reject(
        "enum E{A,B} cell Bad(x:in Bits<2>)->q:E{q:=unpack<E>(x)}",
        "exact packed width",
    );
    reject(
        "bundle P{a:[2] UInt<4>} cell Bad(x:in Bits<7>)->q:P{q:=unpack<P>(x)}",
        "exact packed width",
    );
    reject(
        "cell Bad(x:in UInt<8>)->q:UInt<8>{q:=unpack<UInt<8>>(x)}",
        "exact packed width",
    );
    reject("const W:nat=bits_of<Clock>()", "packable");
}

#[test]
fn explicit_conversions_and_slice_constraints() {
    let rtl = emit(
        "cell Good(x:in UInt<8>,s:in UInt<2>, a:out UInt<4>, b:out UInt<4>, c:out UInt<8>){
        const HI:nat=7; const LO:nat=2
        a:=x[HI:LO+2]
        b:=x[s +: LO*2]
        const OUT:nat=8
        c:=as_uint(resize<OUT>(as_sint(as_bits(x))))
    }",
    );
    assert!(rtl.contains("+:") && rtl.contains("$signed"), "{rtl}");
    for expr in [
        "zext<7>(x)",
        "sext<7>(x)",
        "truncate<9>(x)",
        "truncate<0>(x)",
        "resize<0>(x)",
        "x[1:2]",
        "x[x:2]",
        "x[0 +: 0]",
        "x[5 +: 4]",
        "x[0 +: x]",
        "as_uint(x,x)",
        "as_bits<2>(x)",
    ] {
        reject(
            &format!("cell Bad(x:in UInt<8>)->q:UInt<8>{{q:={expr}}}"),
            if expr.starts_with("x[") && !expr.contains("+:") {
                "slice bounds"
            } else {
                "expected"
            },
        );
    }
}

#[test]
fn array_index_proofs_use_exclusive_loop_upper_bound() {
    emit("cell Arr(x:in [5] UInt<8>, i:in UInt<2>)->y:UInt<8>{y:=x[i]}");
    for index in ["2*k", "k+4"] {
        emit(&format!(
            "cell Test(x:in [8] UInt<8>)->y:[4] UInt<8>{{for k in 0..4 {{y[k]:=x[{index}]}}}}"
        ));
    }
    reject(
        "cell Arr(x:in [3] UInt<8>, i:in UInt<2>)->y:UInt<8>{y:=x[i]}",
        "bounds",
    );
    reject(
        "cell Test(x:in [8] UInt<8>)->y:[4] UInt<8>{for k in 0..4 {y[k]:=x[k+5]}}",
        "bounds",
    );
}

#[test]
fn memory_depth_mask_and_image_diagnostics() {
    reject(
        "const N:nat=3 cell Bad()->q:UInt<8>{mem m:[N+1] UInt<8> q:=mem_read_comb(m,4)}",
        "memory address below",
    );
    reject("const W:nat=bits_of<UInt<W>>()", "packable");
    for stmt in [
        "mem_write(m,clk,en,8,d)",
        "mem_read_sync(m,clk,en,7+1,q)",
        "q:=mem_read_comb(m,N)",
        "mem_write_masked(m,clk,en,mask,UInt<4>(8),d)",
    ] {
        reject(
            &format!(
                "const N:nat=8 cell Bad(clk:in Clock,en:in Bit,d:in UInt<8>,q:out UInt<8>,mask:in Bits<2>){{mem m:[N] UInt<8> {stmt}}}"
            ),
            "memory address below",
        );
    }
    for (t, m) in [
        ("UInt<8>", "Bits<3>"),
        ("[2] UInt<4>", "UInt<4>"),
        ("UInt<8>", "SInt<2>"),
    ] {
        reject(
            &format!(
                "cell Bad(clk:in Clock,x:in {t},mask:in {m}){{mem m:[2] {t} mem_write_masked(m,clk,1,mask,0,x)}}"
            ),
            "one bit per equal lane",
        );
    }
    for (decl, msg) in [
        ("mem m:[2] SInt<8>=[-129,0]", "constant word"),
        ("mem m:[2] UInt<8>=[1]", "single initializer"),
        ("mem m:[2] UInt<8>=[256,1]", "constant word"),
        ("mem m:[2] UInt<8>=[x,1]", "constant word"),
        (
            "@mem_init_file(\"fw.hex\") mem m:[2] UInt<8>=[1,2]",
            "single initializer",
        ),
    ] {
        reject(&format!("cell Bad(x:in UInt<8>){{{decl}}}"), msg);
    }
}

#[test]
fn synthesis_attributes_are_tied_to_their_own_declarations() {
    let rtl = emit(
        r#"@sv_attr("keep")
        cell Check(clk:in Clock,x:in UInt<8>)->y:UInt<8>{
            @sv_attr("keep") signal s:UInt<8> := x
            @sv_attr("async_reg","true") reg r:UInt<8>
            next r := s
            y := r
        }"#,
    );
    for pat in [
        "(* keep *)\nmodule Check",
        "(* keep *)\n  wire [7:0] s",
        "(* async_reg = \"true\" *)\n  reg [7:0] r",
    ] {
        assert!(rtl.contains(pat), "{rtl}");
    }
    for attr in [
        "@sv_attr(\"bad *)\")",
        "@sv_attr(1)",
        "@sv_attr(\"keep\",1)",
        "@mem_init_file(\"\")",
    ] {
        reject(&format!("{attr} cell Bad(){{}}"), "requires");
    }
}
