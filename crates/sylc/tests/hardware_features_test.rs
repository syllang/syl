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
fn hardware_constant_aliases_keep_one_width_conversion_per_declaration_boundary() {
    use std::fmt::Write;
    let emit_chain = |depth: usize| {
        let mut source = String::from("const N:nat=127 const G0:SInt<8> = N\n");
        for i in 0..depth {
            let ty = if i % 2 == 0 { ":SInt<8>" } else { "" };
            writeln!(source, "const G{}{ty} = (G{i})", i + 1).unwrap();
        }
        writeln!(source, "cell T()->q:SInt<16>{{const L0 = G{depth}").unwrap();
        for i in 0..depth {
            let ty = if i % 2 == 0 { "" } else { ":SInt<8>" };
            writeln!(source, "const L{}{ty} = (L{i})", i + 1).unwrap();
        }
        writeln!(source, "q:=resize<16>(L{depth}+1)}}").unwrap();
        emit(&source)
    };
    assert_eq!(emit_chain(512), emit_chain(0));
}

#[test]
fn folding_constants_keeps_select_validation_and_unique_guards() {
    reject(
        "const K:SInt<8> = select priority{true=>1-3} cell T()->q:SInt<8>{q:=K}",
        "not supported by hardware value lowering",
    );
    let rtl = emit(
        "const K:SInt<8> = select unique{true=>1-3,true=>7,default=>4}
         cell T()->q:SInt<8>{q:=K}",
    );
    assert!(rtl.contains("/* unique */"), "{rtl}");
}

#[test]
fn typed_constants_reject_runtime_reads_and_out_of_range_values() {
    for expr in [
        "match true{true=>7,false=>x}",
        "select priority{Flag=>7,default=>x}",
    ] {
        reject(
            &format!(
                "cell T(x:in UInt<8>)->q:UInt<8>{{const Flag:Bit=1 const K:UInt<8> = {expr} q:=K}}"
            ),
            "not valid in elaboration context",
        );
    }
    reject(
        "fn pass(a:SInt<8>)->SInt<8>{a}
         cell T(x:in SInt<8>)->q:SInt<8>{const K=pass(x) q:=K}",
        "unknown elaboration identifier x",
    );
    reject(
        "cell T(x:in SInt<8>)->q:SInt<8>{const K=x q:=K}",
        "unknown elaboration identifier",
    );
    for expr in ["x", "x+1", "SInt<8>(x)", "(-2)+x"] {
        reject(
            &format!("cell T(x:in SInt<8>)->q:SInt<8>{{const K:SInt<8> = {expr} q:=K}}"),
            "unknown elaboration identifier",
        );
    }
    reject(
        "cell T(clk:in Clock)->q:UInt<8>{reg x:UInt<8> next x:=0 const K:UInt<8> = x q:=K}",
        "unknown elaboration identifier",
    );
    for (ty, expr) in [("SInt<8>", "-129"), ("UInt<8>", "1-3"), ("Bit", "(1-3)+4")] {
        let decl = format!("const K:{ty} = {expr}");
        reject(&format!("{decl} cell T(){{}}"), "out of range");
        reject(&format!("cell T(){{{decl}}}"), "out of range");
    }
    for expr in [
        "match true{true=>(1-3)+256,false=>7}",
        "match 1{0=>7,_=>(1-3)+256}",
        "select priority{true=>(1-3)+256,default=>7}",
    ] {
        reject(
            &format!("const K:nat={expr} cell T()->q:UInt<8>{{q:=K}}"),
            "literal 256 out of range",
        );
    }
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
        "340282366920938463463374607431768211456",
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
    // A wide declaration can hold values that the u128 inline image cannot.
    reject(
        "const One:UInt<256> = 1 const High:UInt<256> = One << 200
         cell Bad(){mem m:[2] UInt<256> = [High,0]}",
        "128-bit inline memory image",
    );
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

#[test]
fn type_math_folds_dimensions_without_a_trailing_generic_comma() {
    for default in ["8", "pow2(3)"] {
        let rtl = emit(&format!(
            "cell G<D:nat={default},W:nat=max(1,clog2(D))>(x:in UInt<W>)->y:UInt<W>{{y:=x}}"
        ));
        assert!(rtl.contains("$clog2(D)"), "{rtl}");
    }
    for width in ["clog2(D)", "max(1,clog2(D))"] {
        let rtl = emit(&format!(
            "cell G<D:nat=8>(x:in UInt<{width}>)->y:UInt<{width}>{{y:=x}}"
        ));
        assert!(rtl.contains("$clog2(D)"), "{rtl}");
    }
    for n in ["pow2(K)", "clog2(256)", "min(8,16)", "max(1,8)"] {
        let rtl = emit(&format!(
            "const K:nat=3 cell G(x:in [{n}] UInt<8>)->y:UInt<8>{{y:=x[7]}}"
        ));
        assert!(
            rtl.contains("((8)*(8))") && !rtl.contains("unsupported_const_expr"),
            "{rtl}"
        );
        reject(
            &format!(
                "const K:nat=3 cell G()->q:UInt<8>{{mem m:[{n}] UInt<8> q:=mem_read_comb(m,8)}}"
            ),
            "memory address below",
        );
    }
    let rtl = emit("cell G<K:nat=3>(x:in [pow2(K)] UInt<8>)->q:UInt<8>{q:=x[7]}");
    assert!(rtl.contains("1 << (K)"), "{rtl}");
    reject(
        "cell G<K:nat=3>(x:in [pow2(K)] UInt<8>)->q:UInt<8>{q:=x[8]}",
        "bounds",
    );
    reject("cell G<D:nat=pow2(64)>(){}", "pow2 exponent");
    reject("cell G(x:in [pow2(64)] UInt<8>){}", "array dimension");
    reject("cell G(x:in [is_pow2(4)] UInt<8>){}", "array dimension");
}

#[test]
fn packed_widths_follow_enum_storage_and_generic_arguments() {
    for ty in ["Bits", "UInt", "SInt"] {
        let src = format!(
            "enum E:{ty}<3>{{A,B}} const W:nat=bits_of<E>() cell G(x:in E,q:out Bits<W>,y:out E){{ q:=pack(x) y:=unpack<E>(pack(x)) }}"
        );
        let rtl = emit(&src);
        assert!(
            rtl.contains("[2:0] x") && rtl.contains("[2:0] q") && rtl.contains("[2:0] y"),
            "{rtl}"
        );
        reject(
            &format!("enum E:{ty}<3>{{A,B}} cell G(x:in Bits<1>)->y:E{{y:=unpack<E>(x)}}"),
            "exact packed width",
        );
    }
    let rtl = emit(
        "cell G<W:nat=8>(x:in UInt<W>,q:out Bits<W>,y:out UInt<W>){
        const N:nat=bits_of<UInt<W>>()
        signal b:Bits<N> := pack(x)
        q:=b y:=unpack<UInt<W>>(pack(x))
    }",
    );
    assert!(
        rtl.contains("localparam N = W") && rtl.contains("[(W)-1:0] q"),
        "{rtl}"
    );
    emit("cell G<W:nat>(x:in UInt<W>)->q:Bits<bits_of<UInt<W>>()>{q:=pack(x)}");
    let src = "cell G<W:nat=32,M:nat=4>(clk:in Clock,d:in UInt<W>,mask:in Bits<M>){
        mem m:[8] UInt<W>
        mem_write_masked(m,clk,1,mask,0,d)
    }";
    let rtl = emit(src);
    assert!(
        rtl.contains("(W)/(M)") && rtl.contains("mask[syl$lane]"),
        "{rtl}"
    );
    emit(&src.replace("Bits<M>", "Bits<4>"));
    reject(&src.replace("=32", "=31"), "equal lane");
    reject(
        "cell G<W:nat=8>(x:in UInt<W>)->q:UInt<4>{q:=zext<4>(x)}",
        "extension",
    );
}

#[test]
fn addresses_and_slices_check_converted_and_expanded_values() {
    for index in [
        "as_uint(UInt<4>(8))",
        "zext<8>(UInt<4>(8))",
        "as_bits(UInt<4>(8))",
        "as_uint(SInt<4>(-1))",
        "UInt<4>(8) >>> 1",
        "as_uint(SInt<4>(-8) >> 1)",
        "truncate<4>(UInt<5>(8))",
        "resize<4>(UInt<4>(8))",
        "sext<8>(UInt<4>(8))",
        "0x1_0000_0000_0000_0000",
    ] {
        for statement in [
            format!("q:=mem_read_comb(m,{index})"),
            format!("mem_read_sync(m,clk,1,{index},q)"),
            format!("mem_write(m,clk,1,{index},d) q:=d"),
            format!("mem_write_masked(m,clk,1,mask,{index},d) q:=d"),
        ] {
            reject(
                &format!(
                    "cell G(clk:in Clock,d:in UInt<8>,mask:in Bits<2>)->q:UInt<8>{{mem m:[8] UInt<8> {statement}}}"
                ),
                "memory address below",
            );
        }
        reject(
            &format!("cell G(x:in UInt<8>)->q:UInt<4>{{q:=x[{index} +: 4]}}"),
            "in-bounds part-select",
        );
    }
    emit("cell G()->q:UInt<8>{mem m:[8] UInt<8> q:=mem_read_comb(m,truncate<3>(UInt<4>(8)))}");
    for index in ["k+1", "UInt<4>(k+1)", "as_uint(UInt<4>(k+1))"] {
        reject(
            &format!(
                "cell G()->q:[8] UInt<8>{{mem m:[8] UInt<8> for k in 0..8 {{q[k]:=mem_read_comb(m,{index})}}}}"
            ),
            "index 8",
        );
    }
    reject(
        "cell G()->q:[9] UInt<8>{mem m:[8] UInt<8> for k in 0..9 {q[k]:=mem_read_comb(m,k)}}",
        "index 8",
    );
    reject(
        "cell G(x:in UInt<8>)->q:[6] UInt<4>{for k in 0..6 {q[k]:=x[k +: 4]}}",
        "index 5",
    );
    reject(
        "cell G(clk:in Clock,d:in UInt<8>){mem m:[8] UInt<8> for k in 8..9 {mem_write(m,clk,1,k,d)}}",
        "index 8",
    );
    for index_ty in ["SInt<2>", "Bits<2>"] {
        reject(
            &format!("cell G(i:in {index_ty},a:in [4] Bit)->q:Bit{{q:=a[i]}}"),
            "unsigned array index",
        );
    }
    emit("cell G(i:in Bit,a:in [2] Bit)->q:Bit{q:=a[i]}");
}

#[test]
fn wide_radix_literals_and_negative_images_have_separate_limits() {
    for n in [1u128 << 64, 1u128 << 80, u128::MAX] {
        for literal in [
            format!("0X{n:X}"),
            format!("0b{n:b}"),
            format!("0o{n:o}"),
            n.to_string(),
        ] {
            emit(&format!("cell G()->q:UInt<128>{{q:={literal}}}"));
        }
    }
    let rtl = emit(
        "cell G()->q:SInt<65>{mem m:[2] SInt<65>=[-1,-0x1_0000_0000_0000_0000] q:=mem_read_comb(m,0)}",
    );
    assert!(
        rtl.contains("65'h1ffffffffffffffff") && rtl.contains("65'h10000000000000000"),
        "{rtl}"
    );
    reject(
        "cell G(){mem m:[1] SInt<65>=[-0x1_0000_0000_0000_0001]}",
        "constant word",
    );
    reject(
        "cell G(){mem m:[1] UInt<64>=[0x1_0000_0000_0000_0000]}",
        "constant word",
    );
    reject("const N:nat=18446744073709551616", "64-bit nat");
    reject(
        "cell G()->q:UInt<64>{q:=0x1_0000_0000_0000_0000}",
        "literal fitting 64 bits",
    );
}

#[test]
fn sv_attributes_reject_reserved_identifiers_and_block_delimiters() {
    for key in [
        "attr$1",
        "module",
        "endmodule",
        "wire",
        "reg",
        "always",
        "logic",
        "generate",
        "endinterface",
        "class",
        "unique",
        "assign",
        "for",
        "case",
    ] {
        reject(&format!("@sv_attr(\"{key}\") cell G(){{}}"), "non-reserved");
    }
    for v in ["*)", "(*", "*) wire x; (*", "a\\nb"] {
        reject(
            &format!("@sv_attr(\"keep\",\"{v}\") cell G(){{}}"),
            "attribute delimiters",
        );
    }
    let rtl = emit(r#"@sv_attr("Keep_2","yes") cell G(){}"#);
    assert!(rtl.contains(r#"(* Keep_2 = "yes" *)"#));
}

#[test]
fn width_dependencies_survive_const_function_lowering() {
    reject(
        "fn width()->nat{bits_of<UInt<W>>()} const W:nat=width()",
        "packable",
    );
    reject(
        "const A:nat=bits_of<UInt<B>>() const B:nat=bits_of<UInt<A>>()",
        "packable",
    );
    emit(
        "const W:nat=8 fn width()->nat{bits_of<UInt<W>>()} const K:nat=width()
         cell Pass(x:in UInt<K>)->data:UInt<8>{data:=x}",
    );
}

#[test]
fn static_slice_targets_check_bounds_and_rhs_width() {
    let source = "cell Slice(a:in UInt<4>, b:in UInt<4>)->y:UInt<8>{
        signal x:UInt<8> x[7:4]:=a x[3:0]:=b y:=x
    }";
    let rtl = emit(source);
    assert!(rtl.contains("assign x[7:4] = a;"), "{rtl}");
    assert!(rtl.contains("assign x[3:0] = b;"), "{rtl}");
    reject(&source.replace("7:4", "8:5"), "slice bounds");
    reject(&source.replace("7:4", "a:4"), "slice bounds");
    reject(&source.replace("7:4", "3:6"), "slice bounds");
    reject(&source.replace("7:4", "6:3"), "duplicate hardware driver");
    reject(&source.replace("7:4", "7:5"), "type mismatch");
}
