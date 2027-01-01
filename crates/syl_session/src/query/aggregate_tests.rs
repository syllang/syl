//! Differential checks against the full HIR and TIR aggregates.

use super::*;
use crate::query::{FileSpec, Generation, lower::symbols_in_files};
use syl_sema::OpaqueSummaryTable;

fn compare(sources: &[(&str, &str)]) -> (Vec<Diagnostic>, Vec<Diagnostic>) {
    let specs = sources
        .iter()
        .enumerate()
        .map(|(i, (module, text))| FileSpec {
            uri: format!("untitled:test/{i}"),
            text: text.to_string(),
            source_id: i as u32,
            module_path: vec![module.to_string()],
            scope: Default::default(),
            version: 1,
        })
        .collect::<Vec<_>>();
    let store = Generation::from_specs(&specs, &OpaqueSummaryTable::new());
    let db = &store.db;
    let revision = store.revision;
    let symbols = symbols_in_files(db, revision.files(db));
    let hir = hir_diagnostics(db, revision, &symbols);
    let tir = tir_diagnostics(db, revision, &symbols);
    assert_eq!(
        hir,
        analysis_for_symbols(db, revision, &symbols).diagnostics()
    );
    assert_eq!(tir, tir_for_symbols(db, revision, &symbols).diagnostics());
    (hir, tir)
}

#[test]
fn healthy_alias_closure_and_empty_package_match_full_arenas() {
    assert_eq!(compare(&[]), (vec![], vec![]));
    assert_eq!(
        compare(&[
            ("widths", "const A = B\nconst B = C\nconst C = 8\n"),
            ("app", "use widths.A\ncell Top(x: in UInt<A>) {}\n"),
        ]),
        (vec![], vec![])
    );
}

#[test]
fn failed_closures_preserve_diagnostic_order_and_locations() {
    let (hir, _) = compare(&[
        ("base", "const A = B\nconst B = unknown\n"),
        ("app", "use base.A\ncell Top(x: in Missing) {}\n"),
    ]);
    assert!(!hir.is_empty());
    let (duplicate, _) = compare(&[("app", "cell A() {}"), ("app", "cell B() {}")]);
    assert!(!duplicate.is_empty());
    let (_, tir) = compare(&[("app", "cell Top(x: in UInt<2>, y: out Bit) { y := x }")]);
    assert!(!tir.is_empty());
}
