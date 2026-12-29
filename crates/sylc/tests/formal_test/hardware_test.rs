use super::*;

#[test]
fn external_memory_images_are_never_silently_rebound_in_solver_workdirs() {
    let p = Project::new(
        r#"cell Top(clk: in Clock, addr: in UInt<1>) -> y: UInt<8> {
        @mem_init_file("fw.hex") mem words: [2] UInt<8>
        signal q: UInt<8> := mem_read_comb(words, addr)
        y := q
        assert(q eq 0, "expected zero")
    }"#,
    );
    p.write("fw.hex", "00\n01\n");
    let out = p
        .command(&["prove", "--top", "Top", "--out-dir", "proof"])
        .env("PATH", p.0.path())
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    let diagnostic = &report(&out)["diagnostics"][0];
    assert_eq!(diagnostic["code"], "E_FORMAL", "{out:?}");
    assert!(
        diagnostic["message"]
            .as_str()
            .unwrap()
            .contains("@mem_init_file")
    );
    assert!(!p.0.path().join("proof").exists());
    assert_eq!(p.read("fw.hex"), "00\n01\n");
}

const MASKED: &str = r#"cell Top(clk: in Clock, a: in UInt<1>, d: in UInt<16>, en: in Bit) -> y: UInt<16> {
    mem words: [2] UInt<16> = [0xabab, 0xcdcd]
    mem_write_masked(words, clk, en, Bits<2>(1), a, d)
    signal q: UInt<16> := mem_read_comb(words, a)
    y := q
    assert((q[15:8] eq 0xab) or (q[15:8] eq 0xcd), "upper byte corrupted")
}"#;

#[test]
fn rejects_z_in_resize_dynamic_part_select_and_masked_memory_write() {
    for source in [
        r#"cell Top(clk: in Clock, a: in UInt<8>) -> y: UInt<8> {
            signal b: UInt<8> := resize<8>(z<UInt<4>>())
            y := b
            assert(b eq a, "expected a")
        }"#
        .to_owned(),
        r#"cell Top(clk: in Clock, a: in UInt<8>) -> y: UInt<4> {
            signal b: UInt<4> := a[z<UInt<2>>() +: 4]
            y := b
            assert(b eq 0, "expected zero")
        }"#
        .to_owned(),
        MASKED.replace("Bits<2>(1)", "z<Bits<2>>()"),
    ] {
        let p = Project::new(&source);
        let out = p
            .command(&["prove", "--top", "Top"])
            .env("PATH", p.0.path())
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(1));
        let diagnostic = &report(&out)["diagnostics"][0];
        assert_eq!(diagnostic["code"], "E_FORMAL", "{out:?}");
        assert!(
            diagnostic["message"]
                .as_str()
                .unwrap()
                .contains("high-impedance")
        );
        assert!(!p.0.path().join("target").exists());
    }
}

#[test]
fn real_sby_respects_inline_memory_images_and_write_enable_lanes() {
    if !tools_available() {
        return;
    }
    let check =
        |source| Project::new(source).run(&["prove", "--bmc", "--top", "Top", "--depth", "3"]);
    result(&check(MASKED), "bounded", true);
    let overwrite = MASKED.replace("Bits<2>(1)", "Bits<2>(3)");
    let failure = result(&check(&overwrite), "failed", false);
    let replay = &failure["native_replay"];
    assert_eq!(replay["status"], "reproduced", "{failure}");
    assert_eq!(replay["failure"]["cycle"], 2);
    assert_eq!(replay["failure"]["message"], "upper byte corrupted");
}
