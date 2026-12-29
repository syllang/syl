#[path = "../examples/fixtures/compile_test.rs"]
mod fixture;

use std::sync::Arc;
use syl_sim::{ParamValue, SimDesign, SimLoadError, Value, bench::TestPlan};

const ROM: &str = r#"cell Rom<W: nat = 8, SWAP: bool = false>() -> q: UInt<W> {
    if SWAP {
        @mem_init_file("alternate.hex")
        mem other: [2] UInt<W>
        q := mem_read_comb(other, 1)
    } else {
        @mem_init_file("image.hex")
        mem words: [2] UInt<W>
        q := mem_read_comb(words, 1)
    }
}
cell Unused() -> q: Bit {
    @mem_init_file("missing.hex") mem data: [2] Bit
    q := mem_read_comb(data, 0)
}"#;

#[test]
fn only_concrete_memories_request_an_image_including_with_trace_bindings() {
    let output = fixture::compile(&[("example", ROM)]);
    let hw = output.hwir().unwrap();
    let load = |declared: &str| {
        assert_eq!(declared, "image.hex");
        Ok(Arc::from("@1 a5"))
    };
    let native = SimDesign::from_hwir_with_images(hw, "Rom", &Default::default(), load).unwrap();
    let (linked, _) =
        SimDesign::from_hwir_with_bindings_and_images(hw, "Rom", &Default::default(), load)
            .unwrap();
    for design in [native, linked] {
        let [mem] = design.memories.as_slice() else {
            panic!("expected just the selected memory");
        };
        assert_eq!(mem.init_file.as_deref(), Some("image.hex"));
        assert_eq!(mem.initial.len(), 1);
        assert_eq!(mem.initial[&1], Value::from_u64(8, 0xa5));
    }

    let plan = TestPlan::parse(
        br#"{"schema_version":1,"top":"Rom","params":{"SWAP":true},"steps":[{"expect":{"q":255}}]}"#,
    )
    .unwrap();
    assert_eq!(plan.top(), "Rom");
    let design = plan
        .design_with_images(hw, |declared| {
            assert_eq!(declared, "alternate.hex");
            Ok(Arc::from("@1 ff"))
        })
        .unwrap();
    let report = plan
        .compile(&design)
        .unwrap()
        .run(Default::default())
        .unwrap();
    assert_eq!(report.status, "PASS");
}

#[test]
fn read_and_parse_errors_retain_the_memory_declaration_and_effective_geometry() {
    let output = fixture::compile(&[("example", ROM)]);
    let hw = output.hwir().unwrap();
    for (image, reason) in [
        (Err("read failed".to_owned()), "read failed"),
        (Ok(Arc::from("10")), "word exceeds memory width"),
        (Ok(Arc::from("@2 f")), "address outside memory"),
    ] {
        let params = [("W".into(), ParamValue::Nat(4))].into();
        let failure =
            SimDesign::from_hwir_with_images(hw, "Rom", &params, |_| image.clone()).unwrap_err();
        let SimLoadError::Image {
            declared,
            span,
            message,
        } = failure
        else {
            panic!("expected an image error, got {failure}");
        };
        assert_eq!(declared, "image.hex");
        assert_eq!(&ROM[span.start..span.end], "mem words: [2] UInt<W>");
        assert!(message.contains(reason), "{message}");
    }
}

#[test]
fn syntax_only_validation_accepts_sparse_data_before_dimensions_are_known() {
    for text in [
        "",
        "/* rom */ @1_00 a5_ff // wide\n @1 0x_zz",
        "@3 aa @0 55 ff 00",
        "FF @0 00",
    ] {
        syl_sim::SimMem::validate_hex_syntax(text).unwrap();
    }
    for text in ["@2 xyz", "@not_an_address", "/* comment", "@ffff_ffff 3"] {
        assert!(
            syl_sim::SimMem::validate_hex_syntax(text).is_err(),
            "{text}"
        );
    }
}
