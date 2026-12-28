use super::DriverLoopGuard;
use crate::{
    driver::place::{DriverBound, DriverExpr},
    eir::{EirGuard, EirGuardFrame},
};
use syl_span::Span;

#[test]
fn single_loop_bounds_accept_symbolic_part_array() {
    let frame = EirGuardFrame::loop_frame("gen_i", "i", "0", "N", Span::default());
    let guard = EirGuard::from_frames(&[frame]);
    let bounds = DriverLoopGuard::new(&guard)
        .single_loop_bounds()
        .expect("single loop guard must expose symbolic bounds");

    assert!(bounds.index_matches(&DriverExpr::Ident("i".to_string())));
    assert!(bounds.covers_part_array(&DriverBound::new("N * 8"), &DriverBound::new("8")));
}

#[test]
fn single_loop_context_keeps_branch_residual() {
    let frames = [
        EirGuardFrame::loop_frame("gen_i", "i", "0", "N", Span::default()),
        EirGuardFrame::if_then("branch", Span::default()),
    ];
    let guard = EirGuard::from_frames(&frames);
    let context = DriverLoopGuard::new(&guard)
        .single_loop_after(&EirGuard::root())
        .expect("one loop plus branch context should expose symbolic bounds");

    assert!(
        context
            .bounds()
            .index_matches(&DriverExpr::Ident("i".to_string()))
    );
    assert_eq!(context.into_residual_guard().frames().len(), 1);
}

#[test]
fn single_loop_bounds_reject_branch_context() {
    let frame = EirGuardFrame::if_then("branch", Span::default());
    let guard = EirGuard::from_frames(&[frame]);

    assert!(DriverLoopGuard::new(&guard).single_loop_bounds().is_none());
}

#[test]
fn loop_coverage_preserves_the_declaration_scope() {
    let frames = [
        EirGuardFrame::loop_frame("rows", "i", "0", "N", Span::default()),
        EirGuardFrame::if_then("branch", Span::default()),
        EirGuardFrame::loop_frame("columns", "j", "0", "M", Span::default()),
        EirGuardFrame::if_else("inner", Span::default()),
    ];
    let scope = EirGuard::from_frames(&frames[..2]);
    assert!(
        DriverLoopGuard::new(&scope)
            .single_loop_after(&scope)
            .is_none()
    );

    let guard = EirGuard::from_frames(&frames);
    let loops = DriverLoopGuard::new(&guard);
    let other = EirGuard::from_frames(&frames[1..2]);
    assert!(loops.single_loop_after(&other).is_none());
    let context = loops.single_loop_after(&scope).unwrap();
    assert!(
        context
            .bounds()
            .index_matches(&DriverExpr::Ident("j".into()))
    );
    assert_eq!(
        context.into_residual_guard().frames(),
        &[frames[0].clone(), frames[1].clone(), frames[3].clone()]
    );
}
