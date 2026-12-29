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
fn symbolic_width_resizes_preserve_the_sign_of_inlined_globals() {
    let source = "
        const S:SInt<8> = -2
        const Alias=(S)
        cell Extend<W:nat=8>()->q:SInt<W> {
            const K:SInt<W> = resize<W>(Alias)
            q:=K
        }
        cell Top(a:out SInt<65>, b:out SInt<256>) {
            let x=place Extend<65>()
            let y=inplace Extend<256>()
            a:=x b:=y
        }";
    compare_words(
        "wide_symbolic",
        source,
        &[("a", "1".repeat(64) + "0"), ("b", "1".repeat(255) + "0")],
    );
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

#[test]
fn conversions_keep_local_widths_without_capturing_global_aliases() {
    let source = "
        fn keep(x:SInt<127>)->SInt<127>{x}
        fn short(x:SInt<65>)->SInt<65>{x}
        const S:SInt<8> = -2
        const W:nat = 65
        const Global:SInt<W> = sext<W>(S)
        cell Top(a:out SInt<127>, b:out SInt<65>, c:out SInt<127>) {
            const W:nat = 127
            const Local:SInt<W> = sext<W>(S)
            const X=keep(Local)
            const Y=short(Global)
            const Z=keep(sext<max(1,W)>(S))
            a:=X b:=Y c:=Z
        }";
    compare_words(
        "wide_local",
        source,
        &[
            ("a", "1".repeat(126) + "0"),
            ("b", "1".repeat(64) + "0"),
            ("c", "1".repeat(126) + "0"),
        ],
    );
}

#[test]
fn signed_values_and_top_bits_survive_calls_aliases_and_selected_arms() {
    for w in [65, 127, 128, 256] {
        let shift = w - 1;
        let source = format!(
            "fn hold(x:SInt<{w}>)->SInt<{w}>{{x}}
             fn bits(x:UInt<{w}>)->UInt<{w}>{{x}}
             fn same(a:SInt<{w}>,b:SInt<{w}>)->bool{{a==b}}
             const N:SInt<{w}> = 1-3
             const A = (N)
             const H = hold(x:hold(A))
             const One:UInt<{w}> = 1
             const High:UInt<{w}> = One << {shift}
             const TopBit = bits(High)
             cell Top(direct:out SInt<{w}>, via:out SInt<{w}>, chosen:out SInt<{w}>,
                      shifted:out SInt<{w}>, filled:out UInt<{w}>,
                      msb:out UInt<{w}>, wrapped:out UInt<{w}>, same_bits:out Bit) {{
                 const L:SInt<{w}> = -2
                 const M:SInt<{w}> = match L{{-2=>H,_=>7}}
                 const T=hold(M)
                 const U:UInt<{w}> = (TopBit+High)+1
                 const W=bits(U)
                 const Shift=hold(H >> 63)
                 const Fill=bits(High >>> {w})
                 const E:bool = same(b:L,a:T)
                 direct:=N via:=H chosen:=T msb:=TopBit wrapped:=W
                 shifted:=Shift filled:=Fill
                 if E {{same_bits:=1}} else {{same_bits:=0}}
             }}"
        );
        let minus_two = "1".repeat(shift) + "0";
        compare_words(
            &format!("wide_calls_{w}"),
            &source,
            &[
                ("direct", minus_two.clone()),
                ("via", minus_two.clone()),
                ("chosen", minus_two),
                ("shifted", "1".repeat(w)),
                ("filled", "1".repeat(w)),
                ("msb", format!("1{}", "0".repeat(shift))),
                ("wrapped", "0".repeat(shift) + "1"),
                ("same_bits", "1".into()),
            ],
        );
    }
}

#[test]
fn wide_words_keep_limb_order_and_partial_high_limbs() {
    let source = "
        fn hold(x:UInt<256>)->UInt<256>{x}
        fn mask(x:UInt<127>)->UInt<127>{x}
        const Upper:UInt<256> = 0x8123456789abcdef_fedcba9876543210
        const Lower:UInt<256> = 0x8000000000000001_0123456789abcdef
        const High = hold(Upper)
        const Low = hold(Lower)
        const M = mask(0x7fffffffffffffff_aaaaaaaaaaaaaaaa)
        cell Top(q:out UInt<256>, partial:out UInt<127>) {
            const Packed:UInt<256> = (High << 128) or Low
            const Alias = (Packed)
            const Y=hold(Alias)
            q:=Y partial:=M
        }";
    let upper = 0x8123456789abcdef_fedcba9876543210u128;
    let lower = 0x8000000000000001_0123456789abcdefu128;
    compare_words(
        "wide_limb_order",
        source,
        &[
            ("q", format!("{upper:0128b}{lower:0128b}")),
            ("partial", "1".repeat(63) + &"10".repeat(32)),
        ],
    );
}

#[test]
fn inline_memory_images_accept_wide_constants_when_the_bits_fit() {
    let source = "
        fn keep(x:UInt<127>)->UInt<127>{x}
        const Small:UInt<256> = 15
        const Data:UInt<127> = 0x4123456789abcdef_fedcba9876543210
        const Word=keep(Data)
        cell Top(a:out UInt<256>, b:out UInt<127>) {
            mem first:[2] UInt<256> = [Small,0]
            mem second:[2] UInt<127> = [Word,0]
            a:=mem_read_comb(first,0)
            b:=mem_read_comb(second,0)
        }";
    let data = 0x4123456789abcdef_fedcba9876543210u128;
    compare_words(
        "wide_memory",
        source,
        &[
            ("a", "0".repeat(252) + "1111"),
            ("b", format!("{data:0127b}")),
        ],
    );
}
