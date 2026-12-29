use super::*;

// Compare full bit strings so the reference never narrows the high limbs.
fn compare_words(name: &str, source: &str, expected: &[(&str, String)]) {
    let work = SimulationDir::new(name);
    let design = design(&work, source);
    let mut sim = Simulator::new(&design);
    sim.eval_comb().unwrap();
    let mut bench = String::from("module tb; Top dut(); initial begin #1;\n");
    let mut samples = Vec::new();
    for (port, bits) in expected {
        let actual = sim.read_named(port).unwrap().to_binary();
        assert_eq!(&actual, bits, "{name}.{port}");
        samples.push(actual);
        writeln!(bench, r#"$display("sample %b", dut.{port});"#).unwrap();
    }
    bench.push_str("$finish; end endmodule\n");
    compare_icarus(&work, &bench, &samples);
    if tool_available("verilator") {
        run(
            Command::new("verilator").current_dir(&work.0).args([
                "--lint-only",
                "--top-module",
                "Top",
                "top.sv",
            ]),
            "wide constant lint",
        );
    }
}

#[test]
fn extension_and_reinterpretation_keep_the_source_sign_and_destination_width() {
    for w in [65, 127, 128, 256] {
        let source = format!(
            "fn hold(x:SInt<{w}>)->SInt<{w}>{{x}}
             fn take(x:UInt<{w}>)->UInt<{w}>{{x}}
             fn narrow(x:SInt<8>)->SInt<8>{{x}}
             const S:SInt<8> = -2
             const Extended:SInt<{w}> = sext<{w}>(S)
             const Full=hold(Extended)
             cell Top(s:out SInt<{w}>, z:out SInt<{w}>, u:out UInt<{w}>,
                      n:out SInt<8>, r:out SInt<{w}>) {{
                 const Zeroed:SInt<{w}> = zext<{w}>(S)
                 const Kept=hold(Zeroed)
                 const Raw:Bits<{w}> = as_bits(Full)
                 const Unsigned=take(as_uint(Raw))
                 const Selected:SInt<{w}> = match Full{{-2=>Full,_=>7}}
                 const Chosen=hold(Selected)
                 const Byte=narrow(truncate<8>(Full))
                 const Again=hold(resize<{w}>(Byte))
                 s:=Chosen z:=Kept u:=Unsigned n:=Byte r:=Again
             }}"
        );
        let minus_two = "1".repeat(w - 1) + "0";
        compare_words(
            &format!("wide_ext_{w}"),
            &source,
            &[
                ("s", minus_two.clone()),
                ("z", "0".repeat(w - 8) + "11111110"),
                ("u", minus_two.clone()),
                ("n", "11111110".into()),
                ("r", minus_two),
            ],
        );
    }
}
