//! Call the public APIs as an embedder storing a borrowed cancellation hook.
//! Signature snapshots do not currently capture generic bounds such as `?Sized`.

use super::{STAGES, VALID, analyze, build_modules, completed};
use std::cell::Cell;
use syl_elab::HardwareCompiler;

#[test]
fn every_entry_point_accepts_a_borrowed_dynamic_callback() {
    let compiler = HardwareCompiler::new();
    let tir = analyze(VALID);
    let modules = build_modules(&tir, &["Child", "Top"]);
    let stages = modules.iter().collect::<Vec<_>>();
    let conflict = analyze("cell Bad(y: out Bit) {\n y := 0\n y := 1\n}\n");

    let cancelled = Cell::new(true);
    let token: &dyn Fn() -> bool = &|| cancelled.get();
    assert!(
        compiler
            .compile_tir_with_token(&tir, token)
            .unwrap()
            .is_none()
    );
    assert!(completed(&compiler.output_for_tir_with_token(&tir, token)).is_empty());
    assert!(completed(&compiler.output_from_modules(&stages, token)).is_empty());
    assert!(compiler.diagnostics_with_token(&conflict, token).is_empty());

    cancelled.set(false);
    assert!(
        compiler
            .compile_tir_with_token(&tir, token)
            .unwrap()
            .is_some()
    );
    assert_eq!(
        completed(&compiler.output_for_tir_with_token(&tir, token)),
        STAGES
    );
    assert_eq!(
        completed(&compiler.output_from_modules(&stages, token)),
        STAGES[2..]
    );
    let diagnostics = compiler.diagnostics_with_token(&conflict, token);
    assert_eq!(diagnostics.len(), 1);
    assert_eq!(diagnostics, compiler.diagnostics(&conflict));
}
