//! Project the demand closure into independent semantic and location inputs.
//! Cached arenas carry the anchors used when they were checked. Only the final
//! document-facing queries translate those anchors into live byte positions.
use super::*;
use syl_span::Span;

type Sources = Vec<(Vec<String>, AstFile)>;

#[derive(Debug, PartialEq)]
enum Input {
    // A complete local declaration or demanded signature, including trivia.
    // The parser attaches leading docs and enum layout outside the item span.
    Local(String, Option<String>, Option<syl_syntax::EnumLayout>),
    Exact(Box<Item>),
}

#[derive(Debug, PartialEq)]
struct Module {
    path: Vec<String>,
    source: SourceId,
    doc: Option<String>,
    items: Vec<Input>,
}

#[derive(Debug)]
struct Projection {
    sources: Sources,
    inputs: Vec<Module>,
    anchors: Vec<Span>,
}

#[derive(Debug)]
struct SemanticInput(Arc<Projection>);
impl PartialEq for SemanticInput {
    fn eq(&self, other: &Self) -> bool {
        self.0.inputs == other.0.inputs
    }
}
impl Eq for SemanticInput {}

fn local_input(item: &Item, text: &str, anchors: &mut Vec<Span>) -> Input {
    let mut span = item.span();
    let mut layout = None;
    let doc = match item {
        Item::Cell(i) => {
            if let Some(attr) = i.attrs.first() {
                span = span.join(attr.span);
            }
            &i.doc
        }
        Item::ExternCell(i) => {
            if let Some(attr) = i.attrs.first() {
                span = span.join(attr.span);
            }
            &i.doc
        }
        Item::Bundle(i) => {
            if let Some(attr) = i.attrs.first() {
                span = span.join(attr.span);
            }
            &i.doc
        }
        Item::Enum(i) => {
            layout = Some(i.layout);
            &i.doc
        }
        Item::Use(i) => &i.doc,
        Item::Const(i) => &i.doc,
        Item::Struct(i) => &i.doc,
        Item::Interface(i) => &i.doc,
        Item::Fn(i) => &i.doc,
        Item::Map(i) => &i.doc,
        _ => return Input::Exact(Box::new(item.clone())),
    };
    let Some(slice) = text.get(span.start..span.end) else {
        return Input::Exact(Box::new(item.clone()));
    };
    anchors.push(span);
    Input::Local(slice.to_owned(), doc.clone(), layout)
}

#[salsa::tracked(returns(ref), no_eq)]
fn projection<'db>(
    db: &'db dyn SylDb,
    revision: RevisionInput,
    symbol: SymbolId<'db>,
) -> Arc<Projection> {
    observe_cancel(db);
    let mut anchors = Vec::new();
    let mut inputs = Vec::new();
    let mut sources = Vec::new();
    if let Some(file) = lower::file_for_module(db, revision, symbol.module(db)) {
        let owner = owner_item(db, file, symbol);
        sources = lower::demanded_files(db, revision, file, symbol, &owner.0);
        for (path, ast) in &sources {
            // Keep imported signature coordinates as a dependency of the importer.
            let local =
                path == file.module_path(db) && parsed_file(db, file).diagnostics.is_empty();
            let items = ast
                .items
                .iter()
                .map(|item| {
                    if local {
                        local_input(item, file.text(db), &mut anchors)
                    } else {
                        Input::Exact(Box::new(item.clone()))
                    }
                })
                .collect();
            inputs.push(Module {
                path: path.clone(),
                source: ast.source_id,
                doc: ast.doc.clone(),
                items,
            });
        }
    }
    Arc::new(Projection {
        sources,
        inputs,
        anchors,
    })
}

#[salsa::tracked(returns(ref))]
fn semantic_input<'db>(
    db: &'db dyn SylDb,
    revision: RevisionInput,
    symbol: SymbolId<'db>,
) -> SemanticInput {
    SemanticInput(Arc::clone(projection(db, revision, symbol)))
}
#[salsa::tracked(returns(ref))]
fn live_anchors<'db>(
    db: &'db dyn SylDb,
    revision: RevisionInput,
    symbol: SymbolId<'db>,
) -> Vec<Span> {
    projection(db, revision, symbol).anchors.clone()
}

struct CachedHir {
    anchors: Vec<Span>,
    output: Arc<HirAnalysisOutput>,
}

#[salsa::tracked(returns(ref), no_eq)]
fn owner_hir<'db>(db: &'db dyn SylDb, revision: RevisionInput, symbol: SymbolId<'db>) -> CachedHir {
    observe_cancel(db);
    let input = &semantic_input(db, revision, symbol).0;
    CachedHir {
        anchors: input.anchors.clone(),
        output: Arc::new(lower::hir_from_sources(db, revision, &input.sources)),
    }
}

#[salsa::tracked(returns(ref), no_eq)]
fn owner_tir<'db>(
    db: &'db dyn SylDb,
    revision: RevisionInput,
    symbol: SymbolId<'db>,
) -> Arc<StageOutput<TirAnalysis>> {
    observe_cancel(db);
    Arc::new(
        owner_hir(db, revision, symbol)
            .output
            .stage()
            .check_tir_partial(),
    )
}

fn translate(old: &[Span], live: &[Span], span: Span) -> Span {
    for (from, to) in old.iter().zip(live) {
        if span.source == from.source && span.start >= from.start && span.end <= from.end {
            return Span::new_in(
                to.source,
                to.start + (span.start - from.start),
                to.start + (span.end - from.start),
            );
        }
    }
    span
}

#[salsa::tracked(returns(ref), no_eq)]
pub(super) fn located_hir<'db>(
    db: &'db dyn SylDb,
    revision: RevisionInput,
    symbol: SymbolId<'db>,
) -> Arc<HirAnalysisOutput> {
    let cached = owner_hir(db, revision, symbol);
    let live = live_anchors(db, revision, symbol);
    if cached.anchors == *live {
        return Arc::clone(&cached.output);
    }
    Arc::new(
        cached
            .output
            .relocated(&|span| translate(&cached.anchors, live, span)),
    )
}

#[salsa::tracked(returns(ref), no_eq)]
pub(super) fn located_tir<'db>(
    db: &'db dyn SylDb,
    revision: RevisionInput,
    symbol: SymbolId<'db>,
) -> Arc<StageOutput<TirAnalysis>> {
    let cached = owner_hir(db, revision, symbol);
    let tir = owner_tir(db, revision, symbol);
    let live = live_anchors(db, revision, symbol);
    if cached.anchors == *live {
        return Arc::clone(tir);
    }
    Arc::new(tir.relocated(&|span| translate(&cached.anchors, live, span)))
}
