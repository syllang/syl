use super::*;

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
