use super::{CoverageGap, CoverageRoot, SignalProofs, SymbolicCoverage};
use crate::{
    driver::place::{DriverBound, DriverExpr, DriverPlace},
    eir::{EirBinaryOp, EirBound, EirExpr, EirGuard, EirGuardFrame},
};
use syl_hw::ObjectId;
use syl_span::Span;

#[test]
fn symbolic_loop_coverage_requires_branch_residual_coverage() {
    let port_width = EirBound::new(
        "N * 8",
        EirExpr::binary(EirBinaryOp::Mul, EirExpr::ident("N"), EirExpr::Int(8)),
    );
    let port_width = DriverBound::from_eir_bound(&port_width);
    let scope = EirGuard::root();
    let mut coverage = SymbolicCoverage::new("out", &port_width, CoverageRoot::new(None), &scope);
    let place = DriverPlace::IndexedPartSelect {
        base: Box::new(DriverPlace::test_object(0, "out")),
        index: DriverExpr::Ident("i".to_string()),
        width: DriverBound::new("8"),
    };
    let loop_frame = EirGuardFrame::loop_frame("gen_i", "i", "0", "N", Span::default());
    let then_guard = EirGuard::from_frames(&[
        loop_frame.clone(),
        EirGuardFrame::if_then("branch", Span::default()),
    ]);
    let else_guard = EirGuard::from_frames(&[
        loop_frame,
        EirGuardFrame::if_else("branch", Span::default()),
    ]);

    coverage.add_drive(&place, &then_guard);
    assert!(!coverage.proves_complete_under(&EirGuard::root()));

    coverage.add_drive(&place, &else_guard);
    assert!(coverage.proves_complete_under(&EirGuard::root()));
}

#[test]
fn repeated_symbolic_reads_reuse_only_the_same_object_and_guard() {
    let first = ObjectId::new(1);
    let second = ObjectId::new(2);
    let guard = EirGuard::from_frames(&[EirGuardFrame::if_then("branch", Span::default())]);
    let other = EirGuard::from_frames(&[EirGuardFrame::if_else("branch", Span::default())]);
    let same = guard.clone();
    let mut proofs = SignalProofs::default();
    assert!(proofs.lookup(first, &guard, || Ok(())).is_ok());
    assert!(
        proofs
            .lookup(first, &other, || Err(CoverageGap::default()))
            .is_err()
    );
    assert!(
        proofs
            .lookup(second, &guard, || Err(CoverageGap::default()))
            .is_err()
    );
    assert!(
        proofs
            .lookup(first, &same, || panic!("repeated valid read"))
            .is_ok()
    );
    assert!(
        proofs
            .lookup(first, &other, || panic!("repeated invalid read"))
            .is_err()
    );
}
