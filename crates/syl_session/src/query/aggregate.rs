//! Assemble the HIR and TIR for a group of already analyzed symbols.
//! Dependency discovery and file lowering stay in the lower module.

use std::sync::Arc;

use syl_sema::{HirAnalysisOutput, StageOutput, TirAnalysis};

use super::lower::{duplicate_module_diagnostics, key_from_symbol};
use super::{RevisionInput, SylDb, SymbolId, anchors};

/// One owner returns that owner's HIR. Several owners are remapped by `SymbolKey`
/// into the aggregate arena; the package façade does not lower the files again.
pub(super) fn analysis_for_symbols<'db>(
    db: &'db dyn SylDb,
    revision: RevisionInput,
    symbols: &[SymbolId<'db>],
) -> Arc<HirAnalysisOutput> {
    let extra = duplicate_module_diagnostics(db, revision).clone();
    if let [symbol] = symbols {
        let hir = Arc::clone(anchors::located_hir(db, revision, *symbol));
        if extra.is_empty() {
            return hir;
        }
        return Arc::new(
            syl_sema::aggregate_owner_hir(&[(key_from_symbol(db, *symbol), hir.as_ref())])
                .with_extra_diagnostics(extra),
        );
    }
    let owners = symbols
        .iter()
        .copied()
        .map(|symbol| {
            (
                key_from_symbol(db, symbol),
                Arc::clone(anchors::located_hir(db, revision, symbol)),
            )
        })
        .collect::<Vec<_>>();
    let refs = owners
        .iter()
        .map(|(key, hir)| (key.clone(), hir.as_ref()))
        .collect::<Vec<_>>();
    Arc::new(syl_sema::aggregate_owner_hir(&refs).with_extra_diagnostics(extra))
}

pub(super) fn tir_for_symbols<'db>(
    db: &'db dyn SylDb,
    revision: RevisionInput,
    symbols: &[SymbolId<'db>],
) -> Arc<StageOutput<TirAnalysis>> {
    if let [symbol] = symbols {
        return Arc::clone(anchors::located_tir(db, revision, *symbol));
    }
    let owners = symbols
        .iter()
        .copied()
        .map(|symbol| {
            (
                key_from_symbol(db, symbol),
                Arc::clone(anchors::located_tir(db, revision, symbol)),
            )
        })
        .collect::<Vec<_>>();
    let refs = owners
        .iter()
        .map(|(key, tir)| (key.clone(), tir.as_ref()))
        .collect::<Vec<_>>();
    Arc::new(syl_sema::aggregate_owner_tir(&refs))
}
