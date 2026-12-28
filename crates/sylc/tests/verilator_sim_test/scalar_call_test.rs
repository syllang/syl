use super::*;

#[test]
fn hardware_arguments_keep_the_same_bits_through_const_calls_and_static_guards() {
    let work = SimulationDir::new("scalar_calls");
    let source = r#"
        fn keep(a:SInt<8>)->SInt<8>{a}
        fn same(a:SInt<8>,b:SInt<8>)->bool{a==b}
        const S:SInt<8> = 1-3
        const Alias = (S)
        const Z:SInt<8> = 0
        const N:nat = 1-3
        const I = 1-3
        const X = keep(Alias)
        const Y = keep(a:keep(-2))
        const NN = keep((N))
        const II = keep(I)
        const P:bool = same(b:Z,a:S)
        cell Top(direct:out SInt<8>, via:out SInt<8>, nested:out SInt<8>,
                 explicit_nat:out SInt<8>, inferred_nat:out SInt<8>, branch:out UInt<8>) {
            direct := S
            via := X
            nested := Y
            explicit_nat := NN
            inferred_nat := II
            if P { branch := 257 } else { branch := 3 }
        }
    "#;
    let design = design(&work, source);
    let mut sim = Simulator::new(&design);
    sim.eval_comb().unwrap();
    let native = [
        "direct",
        "via",
        "nested",
        "explicit_nat",
        "inferred_nat",
        "branch",
    ]
    .map(|port| sim.read_named(port).unwrap().to_binary());
    assert_eq!(
        native,
        [
            "11111110", "11111110", "11111110", "00000000", "00000000", "00000011"
        ]
    );
    compare_icarus(
        &work,
        r#"module tb;
            Top dut();
            initial begin #1;
                $display("sample %b", dut.direct);
                $display("sample %b", dut.via);
                $display("sample %b", dut.nested);
                $display("sample %b", dut.explicit_nat);
                $display("sample %b", dut.inferred_nat);
                $display("sample %b", dut.branch);
                $finish;
            end
        endmodule"#,
        &native,
    );
}
