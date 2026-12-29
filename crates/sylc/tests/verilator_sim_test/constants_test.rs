use super::*;

fn compare_constant_outputs(name: &str, source: &str, expected: &[(&str, usize, u128)]) {
    let work = SimulationDir::new(name);
    let design = design(&work, source);
    let mut sim = Simulator::new(&design);
    sim.eval_comb().unwrap();
    let mut native = Vec::new();
    let mut bench = String::from("module tb; Top dut(); initial begin #1;\n");
    for &(port, width, value) in expected {
        let bits = sim.read_named(port).unwrap().to_binary();
        assert_eq!(bits, format!("{value:0width$b}"), "{port}");
        native.push(bits);
        writeln!(bench, r#"$display("sample %b", dut.{port});"#).unwrap();
    }
    bench.push_str("$finish; end endmodule\n");
    compare_icarus(&work, &bench, &native);
}

#[test]
fn conditional_natural_constants_saturate_in_the_selected_arm() {
    let source = "
        const A:nat=match true{true=>1-3,false=>7}
        const B:nat=match 1{0=>7,_=>(1-3)+2}
        const C:nat=select priority{false=>7,default=>(1-3)+3}
        cell Top(a:out UInt<8>, b:out UInt<8>, c:out UInt<8>){a:=A b:=B c:=C}";
    compare_constant_outputs(
        "conditional_natural",
        source,
        &[("a", 8, 0), ("b", 8, 2), ("c", 8, 3)],
    );
}

#[test]
fn local_vector_constants_can_supply_function_arguments() {
    let source = "
        fn pass(a:SInt<8>)->SInt<8>{return a}
        fn count(a:SInt<8>)->nat{return 3}
        fn bits(a:UInt<8>)->UInt<8>{return a}
        cell Top(p:out SInt<8>, n:out SInt<8>, h:out SInt<8>, w:out UInt<8>, u:out UInt<8>) {
            const P:SInt<8> = 8
            const M:SInt<8> = -2
            const G:SInt<8> = 1-3
            const A=G
            const U:UInt<8> = (1-3)+4
            const R=pass(P)
            const N:SInt<8> = pass(a:M)
            const H:SInt<8> = pass(pass(A))
            const W:nat=count(P)
            const B=bits(U)
            p:=R n:=N h:=H w:=W u:=B
        }";
    compare_constant_outputs(
        "local_vector_call",
        source,
        &[
            ("p", 8, 8),
            ("n", 8, 254),
            ("h", 8, 254),
            ("w", 8, 3),
            ("u", 8, 2),
        ],
    );
}

#[test]
fn operands_keep_their_width_before_the_result_is_passed_to_a_function() {
    let source = "
        fn pass_u(x:UInt<8>)->UInt<8>{x}
        fn pass_s(x:SInt<8>)->SInt<8>{x}
        cell Top(u:out UInt<8>, v:out UInt<8>, s:out SInt<8>, t:out SInt<8>,
                 n:out UInt<8>, m:out UInt<8>) {
            const A:UInt<8> = 255
            const B:UInt<8> = 1
            const C:UInt<8> = 2
            const P:SInt<8> = 127
            const Q:SInt<8> = 1
            const R:SInt<8> = 2
            const U:UInt<8> = (A+B)/C
            const S:SInt<8> = (P+Q)/R
            const N:UInt<8> = (255+1)/2
            const X=pass_u(U)
            const Y=pass_s(S)
            const Z=pass_u(N)
            u:=U v:=X s:=S t:=Y n:=N m:=Z
        }";
    // The sums of typed operands wrap before division. The last sum
    // consists of unsized literals, so the assignment is the first resize.
    compare_constant_outputs(
        "intermediate_width",
        source,
        &[
            ("u", 8, 0),
            ("v", 8, 0),
            ("s", 8, 192),
            ("t", 8, 192),
            ("n", 8, 128),
            ("m", 8, 128),
        ],
    );
}

#[test]
fn unsized_operands_and_unused_arms_do_not_widen_typed_intermediates() {
    let source = "
        fn pass(x:UInt<8>)->UInt<8>{x}
        const A:UInt<8> = 255
        const B:UInt<8> = 1
        const C:UInt<8> = 2
        const X:UInt<8> = (A+1)/2
        const Y=pass(X)
        const Z=select priority{false=>7,default=>(A+B)/C}
        cell Top(x:out UInt<8>, y:out UInt<8>, z:out UInt<8>, n:out UInt<8>,
                 m:out UInt<8>, r:out UInt<8>) {
            const N:UInt<8> = (255+B)/C
            const M:UInt<8> = (A+B)/2
            const R:UInt<8> = match true{true=>(A+B)/C,false=>7}
            x:=X y:=Y z:=Z n:=N m:=M r:=R
        }";
    compare_constant_outputs(
        "unsized_operand",
        source,
        &[
            ("x", 8, 0),
            ("y", 8, 0),
            ("z", 8, 0),
            ("n", 8, 0),
            ("m", 8, 0),
            ("r", 8, 0),
        ],
    );
}

#[test]
fn selected_hardware_constants_keep_their_value_through_calls() {
    let source = "
        fn hold(a:SInt<8>)->SInt<8>{return a}
        const N:nat=1-3
        const G:SInt<8> = match true{true=>(N),false=>7}
        const Y=hold(G)
        cell Top(a:out SInt<8>, b:out SInt<8>, c:out SInt<8>, d:out SInt<8>,
                 e:out SInt<8>, f:out SInt<8>, g:out SInt<8>, h:out SInt<8>) {
            const Flag:Bit = 0
            const Q:SInt<8> = match true{true=>1-3,false=>7}
            const R:SInt<8> = match 1{0=>7,_=>N}
            const S:SInt<8> = select priority{Flag=>7,default=>1-3}
            const T=hold(Q)
            const U=hold(R)
            const V=hold(S)
            a:=G b:=Y c:=Q d:=T e:=R f:=U g:=S h:=V
        }";
    compare_constant_outputs(
        "selected_constant_call",
        source,
        &[
            ("a", 8, 0),
            ("b", 8, 0),
            ("c", 8, 254),
            ("d", 8, 254),
            ("e", 8, 0),
            ("f", 8, 0),
            ("g", 8, 254),
            ("h", 8, 254),
        ],
    );
}

#[test]
fn signed_match_keys_use_the_key_width_before_argument_passing() {
    for width in [1, 2, 8, 16, 32, 64] {
        let minimum = -(1i128 << (width - 1));
        let source = format!(
            "fn hold(a:SInt<8>)->SInt<8>{{a}}
             const K:SInt<{width}> = {minimum}
             const G:SInt<8> = match K{{{minimum}=>1-3,_=>7}}
             const Y=hold(G)
             cell Top(a:out SInt<8>, b:out SInt<8>, c:out SInt<8>, d:out SInt<8>) {{
                 const L:SInt<{width}> = {minimum}
                 const M:SInt<8> = match (L){{{minimum}=>1-3,_=>7}}
                 const N:SInt<8> = match L{{-0=>1-3,_=>7}}
                 const P=hold(M)
                 const Q=hold(N)
                 a:=G b:=Y c:=P d:=Q
             }}"
        );
        compare_constant_outputs(
            &format!("signed_match_{width}"),
            &source,
            &[("a", 8, 254), ("b", 8, 254), ("c", 8, 254), ("d", 8, 7)],
        );
    }
}

#[test]
fn fixed_width_constants_preserve_signed_arithmetic_and_declaration_scope() {
    let source = "
        const N:nat=1-3
        const G:SInt<8> = N-2
        const ALIAS=G
        const MAX:nat=127
        const TYPED:SInt<8> = MAX
        const INDIRECT=(TYPED)
        const U:UInt<8> = (1-3)+4
        const W:SInt<80> = -0x1_0000_0000_0000_0000
        fn diff(n:nat)->nat{return n-3}
        const DIRECT:SInt<8> = diff(1)-2
        cell Top(global_q:out SInt<8>, local_q:out SInt<8>, ext:out SInt<16>,
                 neg:out SInt<8>, cmp:out Bit, div_q:out SInt<8>,
                 unsigned_q:out UInt<8>, wide:out SInt<80>,
                 from_fn:out SInt<8>, from_global_fn:out SInt<8>,
                 inferred:out SInt<8>, converted:out SInt<8>, wrapped:out SInt<16>) {
            const N:nat=8
            const L:SInt<8> = 1-3
            const K:SInt<8> = -128
            const F:SInt<8> = diff(1)-2
            const A=ALIAS-1
            const C=SInt<8>(-2)
            const D:SInt<8> = INDIRECT
            const E=(D)
            global_q:=G
            local_q:=L
            ext:=resize<16>(G)
            neg:=K
            cmp:=L < SInt<8>(0)
            div_q:=L / SInt<8>(2)
            unsigned_q:=U
            wide:=W
            from_fn:=F
            from_global_fn:=DIRECT
            inferred:=A
            converted:=C
            wrapped:=resize<16>(E+1)
        }";
    compare_constant_outputs(
        "typed_constant",
        source,
        &[
            ("global_q", 8, 254),
            ("local_q", 8, 254),
            ("ext", 16, 65534),
            ("neg", 8, 128),
            ("cmp", 1, 1),
            ("div_q", 8, 255),
            ("unsigned_q", 8, 2),
            ("wide", 80, (1u128 << 80) - (1u128 << 64)),
            ("from_fn", 8, 254),
            ("from_global_fn", 8, 254),
            ("inferred", 8, 253),
            ("converted", 8, 254),
            ("wrapped", 16, 65408),
        ],
    );
}

#[test]
fn natural_constants_keep_their_value_in_hardware_and_generic_defaults() {
    for mode in ["place", "inplace"] {
        let work = SimulationDir::new(&format!("nat_const_{mode}"));
        let source = format!(
            "const N:nat=1-3
            fn diff(n:nat)->nat{{return n-3}}
            const M:nat=diff(1)
            cell Pick<W:nat,K:nat=N+255>(x:in UInt<W>)->q:UInt<W>{{
                const L:nat=1-3
                const Z:nat=-(1-3)
                if N==0 {{q:=x + K + N + L + M + Z}} else {{q:=0}}
            }}
            cell Top(x:in UInt<8>, a:out UInt<8>, b:out UInt<8>, c:out UInt<8>, d:out SInt<8>){{
                let v={mode} Pick<8,_>(x:x)
                a:=N
                b:=v
                c:=M
                d:=N-2
            }}"
        );
        let design = design(&work, &source);
        let mut sim = Simulator::new(&design);
        sim.drive_named("x", Value::from_u64(8, 42)).unwrap();
        sim.eval_comb().unwrap();
        let native = ["a", "b", "c", "d"].map(|p| sim.read_named(p).unwrap().to_binary());
        assert_eq!(native, ["00000000", "00101001", "00000000", "11111110"]);
        compare_icarus(
            &work,
            r#"module tb;
                wire [7:0] a,b,c,d;
                Top dut(.x(8'd42),.a(a),.b(b),.c(c),.d(d));
                initial begin #1;
                    $display("sample %b",a);
                    $display("sample %b",b);
                    $display("sample %b",c);
                    $display("sample %b",d);
                    $finish;
                end
            endmodule"#,
            &native,
        );
    }
}

#[test]
fn following_a_global_alias_never_captures_a_caller_local() {
    let source = "
        fn count(x:nat)->nat{x}
        const A:nat=1-3
        const G=A
        const J:nat=(G)
        const H:nat=A+1
        cell Top(a:out UInt<8>, b:out UInt<8>, c:out UInt<8>, d:out UInt<8>, e:out UInt<8>) {
            const A:nat=8
            const B:nat=G
            const C:nat=count(J)
            const D:nat=H
            a:=G b:=B c:=C d:=D e:=A
        }";
    compare_constant_outputs(
        "global_const_scope",
        source,
        &[
            ("a", 8, 0),
            ("b", 8, 0),
            ("c", 8, 0),
            ("d", 8, 1),
            ("e", 8, 8),
        ],
    );
}
