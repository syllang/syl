use super::*;

#[test]
fn conditional_natural_constants_saturate_in_the_selected_arm() {
    let work = SimulationDir::new("conditional_natural");
    let source = "
        const A:nat=match true{true=>1-3,false=>7}
        const B:nat=match 1{0=>7,_=>(1-3)+2}
        const C:nat=select priority{false=>7,default=>(1-3)+3}
        cell Top(a:out UInt<8>, b:out UInt<8>, c:out UInt<8>){a:=A b:=B c:=C}";
    let design = design(&work, source);
    let mut sim = Simulator::new(&design);
    sim.eval_comb().unwrap();
    let native = ["a", "b", "c"].map(|p| sim.read_named(p).unwrap().to_binary());
    assert_eq!(native, ["00000000", "00000010", "00000011"]);
    compare_icarus(
        &work,
        r#"module tb; Top dut();
            initial begin #1;
                $display("sample %b", dut.a);
                $display("sample %b", dut.b);
                $display("sample %b", dut.c);
                $finish;
            end
        endmodule"#,
        &native,
    );
}

#[test]
fn fixed_width_constants_preserve_signed_arithmetic_and_declaration_scope() {
    let work = SimulationDir::new("typed_constant");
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
    let design = design(&work, source);
    let mut sim = Simulator::new(&design);
    sim.eval_comb().unwrap();
    let mut native = Vec::new();
    let mut bench = String::from("module tb; Top dut(); initial begin #1;\n");
    for (port, width, value) in [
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
    ] {
        let bits = sim.read_named(port).unwrap().to_binary();
        assert_eq!(bits, format!("{value:0width$b}"), "{port}");
        native.push(bits);
        writeln!(bench, r#"$display("sample %b", dut.{port});"#).unwrap();
    }
    bench.push_str("$finish; end endmodule\n");
    compare_icarus(&work, &bench, &native);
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
    let work = SimulationDir::new("global_const_scope");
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
    let design = design(&work, source);
    let mut sim = Simulator::new(&design);
    sim.eval_comb().unwrap();
    let native = ["a", "b", "c", "d", "e"].map(|p| sim.read_named(p).unwrap().to_binary());
    assert_eq!(
        native,
        ["00000000", "00000000", "00000000", "00000001", "00001000"]
    );
    compare_icarus(
        &work,
        r#"module tb; Top dut();
            initial begin #1;
                $display("sample %b", dut.a);
                $display("sample %b", dut.b);
                $display("sample %b", dut.c);
                $display("sample %b", dut.d);
                $display("sample %b", dut.e);
                $finish;
            end
        endmodule"#,
        &native,
    );
}
