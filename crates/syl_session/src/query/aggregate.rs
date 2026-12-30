//! Assemble the HIR and TIR for a group of already analyzed symbols.
//! Dependency discovery and file lowering stay in the lower module.

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use syl_sema::{HirAnalysisOutput, StageOutput, SymbolKind, TirAnalysis};
use syl_span::Diagnostic;
use syl_syntax::{Expr, Item};

use super::lower::{duplicate_module_diagnostics, file_for_module, key_from_symbol};
use super::{RevisionInput, SylDb, SymbolId, anchors, bound_file};

/// A direct local alias demands its target's full constant declaration,
/// recursively. The first alias in a chain can therefore supply one checked
/// arena for all of them. Keep the original symbol order for aggregation.
fn alias_sources<'db>(
    db: &'db dyn SylDb,
    revision: RevisionInput,
    symbols: &[SymbolId<'db>],
) -> Vec<SymbolId<'db>> {
    let mut sources = symbols.to_vec();
    let mut indices = HashMap::new();
    let mut modules = BTreeSet::new();
    for (i, &symbol) in symbols.iter().enumerate() {
        let module = symbol.module(db).as_slice();
        indices
            .entry((module, symbol.name(db).as_str()))
            .and_modify(|slot| *slot = None)
            .or_insert(Some(i));
        if *symbol.kind(db) == SymbolKind::Const {
            modules.insert(module);
        }
    }
    let mut next = vec![None; symbols.len()];
    let mut referenced = vec![false; symbols.len()];
    for module in modules {
        let Some(file) = file_for_module(db, revision, module) else {
            continue;
        };
        for item in &bound_file(db, file).items {
            let Item::Const(item) = item else { continue };
            let mut value = &item.value;
            while let Expr::Group(inner, _) = value {
                value = inner;
            }
            if let Expr::Ident(name, _) = value
                && let Some(&Some(i)) = indices.get(&(module, item.name.as_str()))
                && let Some(&Some(target)) = indices.get(&(module, name.as_str()))
                && *symbols[i].kind(db) == SymbolKind::Const
                && *symbols[target].kind(db) == SymbolKind::Const
            {
                next[i] = Some(target);
                referenced[target] = true;
            }
        }
    }
    // A shared tail needs only its first root. Keep non-alias terminals as
    // independent owners and leave rootless cycles to the diagnostics path.
    for (root, is_referenced) in referenced.into_iter().enumerate() {
        if is_referenced {
            continue;
        }
        let mut current = root;
        while let Some(target) = next[current].take() {
            if next[target].is_none() {
                break;
            }
            sources[target] = symbols[root];
            current = target;
        }
    }
    sources
}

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
    let sources = alias_sources(db, revision, symbols);
    let refs = symbols
        .iter()
        .copied()
        .zip(sources)
        .map(|(symbol, source)| {
            let mut output = anchors::located_hir(db, revision, source);
            // Keep owner-specific diagnostic order on invalid input.
            if source != symbol && !output.diagnostics().is_empty() {
                output = anchors::located_hir(db, revision, symbol);
            }
            (key_from_symbol(db, symbol), output.as_ref())
        })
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
    let sources = alias_sources(db, revision, symbols);
    let refs = symbols
        .iter()
        .copied()
        .zip(sources)
        .map(|(symbol, source)| {
            let mut output = anchors::located_tir(db, revision, source);
            // Keep owner-specific diagnostic order on invalid input.
            if source != symbol && !output.diagnostics().is_empty() {
                output = anchors::located_tir(db, revision, symbol);
            }
            (key_from_symbol(db, symbol), output.as_ref())
        })
        .collect::<Vec<_>>();
    Arc::new(syl_sema::aggregate_owner_tir(&refs))
}

// Package diagnostics and elaboration only consume the diagnostics, not
// the remapped arenas. The aggregate collects existing owner diagnostics
// (and duplicate modules for HIR). Demand exactly the same owners first.
// On any problem, use the original aggregation path to preserve ordering,
// alias fallback, deduplication and source locations.
pub(super) fn hir_diagnostics<'db>(
    db: &'db dyn SylDb,
    revision: RevisionInput,
    symbols: &[SymbolId<'db>],
) -> Vec<Diagnostic> {
    if duplicate_module_diagnostics(db, revision).is_empty()
        && alias_sources(db, revision, symbols)
            .into_iter()
            .all(|source| {
                anchors::located_hir(db, revision, source)
                    .diagnostics()
                    .is_empty()
            })
    {
        return Vec::new();
    }
    analysis_for_symbols(db, revision, symbols)
        .diagnostics()
        .to_vec()
}

pub(super) fn tir_diagnostics<'db>(
    db: &'db dyn SylDb,
    revision: RevisionInput,
    symbols: &[SymbolId<'db>],
) -> Vec<Diagnostic> {
    if alias_sources(db, revision, symbols)
        .into_iter()
        .all(|source| {
            anchors::located_tir(db, revision, source)
                .diagnostics()
                .is_empty()
        })
    {
        return Vec::new();
    }
    tir_for_symbols(db, revision, symbols)
        .diagnostics()
        .to_vec()
}

#[cfg(test)]
#[path = "aggregate_tests.rs"]
mod aggregate_tests;
