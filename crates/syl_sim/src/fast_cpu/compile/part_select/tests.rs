#[path = "../../../../examples/fixtures/compile_test.rs"]
mod fixture;

use crate::{FastProgram, HwBinaryOp as B, SimDesign, fast_cpu::kernel::FastOp};

#[test]
fn explicit_truncate_only_combines_narrow_unsigned_right_shifts() {
    for (expression, width, expected) in [
        ("truncate<53>(x >> idx)", 53, 1),
        ("truncate<65>(x >> idx)", 65, 0),
        ("truncate<53>(x << idx)", 53, 0),
        ("as_uint(truncate<53>(as_sint(x) >> idx))", 53, 0),
    ] {
        let source = format!(
            "cell Top(x: in UInt<193>, idx: in UInt<10>, y: out UInt<{width}>) {{ y := {expression} }}"
        );
        let ir = fixture::compile(&[("shift", &source)]);
        let design = SimDesign::lower(&ir, "Top", &Default::default()).unwrap();
        let p = FastProgram::new(&design).unwrap();
        // The generic barrel path uses fixed Bits and muxes, without the
        // two checked variable shifts that combine adjacent words.
        for op in [B::Shr, B::Shl] {
            let count = p
                .comb
                .iter()
                .filter(|inst| matches!(inst,FastOp::Binary{op:actual,..} if *actual==op))
                .count();
            assert_eq!(count, expected, "{expression} {op:?}");
        }
    }
}
