use crate::{
    CompletionItem, CompletionItemKind, CompletionResult, DefinitionResult, DocumentSymbolResult,
    GroupedDiagnostics, HoverResult, QueryError,
};
use syl_hir::DefId;
use syl_sema::OpaqueSummaryTable;
use syl_sema::query_support::CompletionKind;
use syl_session::{AnalysisSnapshot, CancellationToken, DocumentUri, Project, ProjectError};
use syl_span::{SourceId, SourcePosition, Span};
use syl_syntax::{AstFile, Item};

use super::{
    completion_context::{CompletionAnalyzer, CompletionContext},
    diagnostics::DiagnosticQueryEngine,
    document_symbols::DocumentSymbolCollector,
    generic::{GenericDefinitionResolver, GenericParamHover},
    import_completion::ImportPathCompletion,
};

/// Protocol-neutral query operations over a session-owned analysis snapshot.
///
/// Implemented for [`AnalysisSnapshot`](syl_session::AnalysisSnapshot) (and
/// related project wrappers). Kept as a trait so `syl_session` owns persisted
/// state while `syl_query` owns editor-facing semantic operations.
///
/// # Main usage flow
///
/// ```text
///  session load / snapshot  -->  AnalysisSnapshot
///                                      |
///                                      v
///                        +------------------------+
///                        |   AnalysisQueries      |
///                        +-----------+------------+
///                                    |
///          +--------------+----------+--------------+
///          |              |          |              |
///          v              v          v              v
///     definition*      hover*   completion*   document_symbols
///     definition_at*   hover_at* completions_at*  symbols
///          |
///          +--> diagnostics grouping APIs (where exposed)
///          +--> doc_for_item / field / module
///          +--> opaque_summaries[ _with_token ]
///
///  * `_with_token` variants honor cooperative cancellation.
///  * `_at` variants take UTF-16 LSP positions; non-`_at` take byte positions.
/// ```
pub trait AnalysisQueries {
    fn doc_for_item(&self, def_id: DefId) -> Option<&str>;

    fn doc_for_field(&self, def_id: DefId, field: &str) -> Option<&str>;

    fn doc_for_module(&self, source_id: SourceId) -> Option<&str>;

    fn opaque_summaries(&self) -> Option<&OpaqueSummaryTable>;

    fn opaque_summaries_with_token(
        &self,
        token: &CancellationToken,
    ) -> Result<Option<&OpaqueSummaryTable>, QueryError>;

    fn definition(&self, uri: &DocumentUri, position: SourcePosition) -> Option<DefinitionResult>;

    fn definition_with_token(
        &self,
        uri: &DocumentUri,
        position: SourcePosition,
        token: &CancellationToken,
    ) -> Result<Option<DefinitionResult>, QueryError>;

    fn definition_at(
        &self,
        uri: &DocumentUri,
        utf16_position: SourcePosition,
    ) -> Option<DefinitionResult>;

    fn definition_at_with_token(
        &self,
        uri: &DocumentUri,
        utf16_position: SourcePosition,
        token: &CancellationToken,
    ) -> Result<Option<DefinitionResult>, QueryError>;

    fn hover(&self, uri: &DocumentUri, position: SourcePosition) -> Option<HoverResult>;

    fn hover_with_token(
        &self,
        uri: &DocumentUri,
        position: SourcePosition,
        token: &CancellationToken,
    ) -> Result<Option<HoverResult>, QueryError>;

    fn hover_at(&self, uri: &DocumentUri, utf16_position: SourcePosition) -> Option<HoverResult>;

    fn hover_at_with_token(
        &self,
        uri: &DocumentUri,
        utf16_position: SourcePosition,
        token: &CancellationToken,
    ) -> Result<Option<HoverResult>, QueryError>;

    fn completion(&self, uri: &DocumentUri, position: SourcePosition) -> CompletionResult;

    fn completion_with_token(
        &self,
        uri: &DocumentUri,
        position: SourcePosition,
        token: &CancellationToken,
    ) -> Result<CompletionResult, QueryError>;

    fn completions_at(&self, uri: &DocumentUri, utf16_position: SourcePosition)
    -> CompletionResult;

    fn completions_at_with_token(
        &self,
        uri: &DocumentUri,
        utf16_position: SourcePosition,
        token: &CancellationToken,
    ) -> Result<CompletionResult, QueryError>;

    fn document_symbols(&self, uri: &DocumentUri) -> Vec<DocumentSymbolResult>;

    fn symbols(&self, uri: &DocumentUri) -> Vec<DocumentSymbolResult>;

    fn all_document_diagnostics(&self) -> Vec<crate::DocumentDiagnostics>;

    fn grouped_diagnostics(&self) -> GroupedDiagnostics;

    fn grouped_diagnostics_with_token(
        &self,
        token: &CancellationToken,
    ) -> Result<GroupedDiagnostics, QueryError>;

    /// Explicit hardware DRC channel containing only elaboration diagnostics.
    /// Ordinary diagnostics and navigation never invoke this path.
    fn background_elaboration_diagnostics(&self) -> GroupedDiagnostics;

    /// Run background hardware diagnostics with cooperative cancellation.
    fn background_elaboration_diagnostics_with_token(
        &self,
        token: &CancellationToken,
    ) -> Result<GroupedDiagnostics, QueryError>;

    fn document_diagnostics(&self, uri: &DocumentUri) -> Option<crate::DocumentDiagnostics>;

    fn document_diagnostics_with_token(
        &self,
        uri: &DocumentUri,
        token: &CancellationToken,
    ) -> Result<Option<crate::DocumentDiagnostics>, QueryError>;

    fn diagnostics_for(&self, uri: &DocumentUri) -> Vec<crate::DiagnosticResult>;

    fn diagnostics_for_with_token(
        &self,
        uri: &DocumentUri,
        token: &CancellationToken,
    ) -> Result<Vec<crate::DiagnosticResult>, QueryError>;
}

impl AnalysisQueries for AnalysisSnapshot {
    fn doc_for_item(&self, def_id: DefId) -> Option<&str> {
        self.hir_analysis().doc_for_item(def_id)
    }

    fn doc_for_field(&self, def_id: DefId, field: &str) -> Option<&str> {
        self.hir_analysis().doc_for_field(def_id, field)
    }

    fn doc_for_module(&self, source_id: SourceId) -> Option<&str> {
        self.hir_analysis().doc_for_module(source_id)
    }

    fn opaque_summaries(&self) -> Option<&OpaqueSummaryTable> {
        self.opaque_summaries()
    }

    fn opaque_summaries_with_token(
        &self,
        token: &CancellationToken,
    ) -> Result<Option<&OpaqueSummaryTable>, QueryError> {
        self.opaque_summaries_with_token(token)
            .map_err(map_project_error)
    }

    fn definition(&self, uri: &DocumentUri, position: SourcePosition) -> Option<DefinitionResult> {
        self.definition_at(uri, position)
    }

    fn definition_with_token(
        &self,
        uri: &DocumentUri,
        position: SourcePosition,
        token: &CancellationToken,
    ) -> Result<Option<DefinitionResult>, QueryError> {
        self.definition_at_with_token(uri, position, token)
    }

    fn definition_at(
        &self,
        uri: &DocumentUri,
        utf16_position: SourcePosition,
    ) -> Option<DefinitionResult> {
        self.definition_at_with_token(uri, utf16_position, &CancellationToken::new())
            .unwrap_or(None)
    }

    fn definition_at_with_token(
        &self,
        uri: &DocumentUri,
        utf16_position: SourcePosition,
        token: &CancellationToken,
    ) -> Result<Option<DefinitionResult>, QueryError> {
        SnapshotQueryEngine::new(self).definition_at(uri, utf16_position, token)
    }

    fn hover(&self, uri: &DocumentUri, position: SourcePosition) -> Option<HoverResult> {
        self.hover_at(uri, position)
    }

    fn hover_with_token(
        &self,
        uri: &DocumentUri,
        position: SourcePosition,
        token: &CancellationToken,
    ) -> Result<Option<HoverResult>, QueryError> {
        self.hover_at_with_token(uri, position, token)
    }

    fn hover_at(&self, uri: &DocumentUri, utf16_position: SourcePosition) -> Option<HoverResult> {
        self.hover_at_with_token(uri, utf16_position, &CancellationToken::new())
            .unwrap_or(None)
    }

    fn hover_at_with_token(
        &self,
        uri: &DocumentUri,
        utf16_position: SourcePosition,
        token: &CancellationToken,
    ) -> Result<Option<HoverResult>, QueryError> {
        SnapshotQueryEngine::new(self).hover_at(uri, utf16_position, token)
    }

    fn completion(&self, uri: &DocumentUri, position: SourcePosition) -> CompletionResult {
        self.completions_at(uri, position)
    }

    fn completion_with_token(
        &self,
        uri: &DocumentUri,
        position: SourcePosition,
        token: &CancellationToken,
    ) -> Result<CompletionResult, QueryError> {
        self.completions_at_with_token(uri, position, token)
    }

    fn completions_at(
        &self,
        uri: &DocumentUri,
        utf16_position: SourcePosition,
    ) -> CompletionResult {
        self.completions_at_with_token(uri, utf16_position, &CancellationToken::new())
            .unwrap_or_else(|_| CompletionResult::default())
    }

    fn completions_at_with_token(
        &self,
        uri: &DocumentUri,
        utf16_position: SourcePosition,
        token: &CancellationToken,
    ) -> Result<CompletionResult, QueryError> {
        SnapshotQueryEngine::new(self).completions_at(uri, utf16_position, token)
    }

    fn document_symbols(&self, uri: &DocumentUri) -> Vec<DocumentSymbolResult> {
        self.symbols(uri)
    }

    fn symbols(&self, uri: &DocumentUri) -> Vec<DocumentSymbolResult> {
        let Some(file) = self.file_by_uri(uri) else {
            return Vec::new();
        };
        DocumentSymbolCollector::new(self, file).collect()
    }

    fn all_document_diagnostics(&self) -> Vec<crate::DocumentDiagnostics> {
        DiagnosticQueryEngine::new(self).all_document_diagnostics()
    }

    fn grouped_diagnostics(&self) -> GroupedDiagnostics {
        DiagnosticQueryEngine::new(self).grouped_diagnostics()
    }

    fn grouped_diagnostics_with_token(
        &self,
        token: &CancellationToken,
    ) -> Result<GroupedDiagnostics, QueryError> {
        DiagnosticQueryEngine::new(self).grouped_diagnostics_with_token(token)
    }

    fn document_diagnostics(&self, uri: &DocumentUri) -> Option<crate::DocumentDiagnostics> {
        DiagnosticQueryEngine::new(self).document_diagnostics(uri)
    }

    fn background_elaboration_diagnostics(&self) -> GroupedDiagnostics {
        self.background_elaboration_diagnostics_with_token(&CancellationToken::new())
            .unwrap_or_else(|_| GroupedDiagnostics::new(Vec::new()))
    }

    fn background_elaboration_diagnostics_with_token(
        &self,
        token: &CancellationToken,
    ) -> Result<GroupedDiagnostics, QueryError> {
        DiagnosticQueryEngine::new(self).background_elaboration_diagnostics_with_token(token)
    }

    fn document_diagnostics_with_token(
        &self,
        uri: &DocumentUri,
        token: &CancellationToken,
    ) -> Result<Option<crate::DocumentDiagnostics>, QueryError> {
        self.grouped_diagnostics_with_token(token).map(|grouped| {
            grouped
                .packages()
                .iter()
                .flat_map(|package| package.documents().iter())
                .find(|document| document.uri() == uri)
                .cloned()
        })
    }

    fn diagnostics_for(&self, uri: &DocumentUri) -> Vec<crate::DiagnosticResult> {
        DiagnosticQueryEngine::new(self).diagnostics_for(uri)
    }

    fn diagnostics_for_with_token(
        &self,
        uri: &DocumentUri,
        token: &CancellationToken,
    ) -> Result<Vec<crate::DiagnosticResult>, QueryError> {
        self.document_diagnostics_with_token(uri, token)
            .map(|document| {
                document
                    .map(|document| document.diagnostics().to_vec())
                    .unwrap_or_default()
            })
    }
}

#[non_exhaustive]
struct SnapshotQueryEngine<'a> {
    snapshot: &'a AnalysisSnapshot,
}

impl<'a> SnapshotQueryEngine<'a> {
    fn new(snapshot: &'a AnalysisSnapshot) -> Self {
        Self { snapshot }
    }

    fn definition_at(
        &self,
        uri: &DocumentUri,
        utf16_position: SourcePosition,
        token: &CancellationToken,
    ) -> Result<Option<DefinitionResult>, QueryError> {
        let Some(span) = self.span_at(uri, utf16_position) else {
            return Ok(None);
        };
        let Some(hir) = self
            .snapshot
            .hir_analysis_for_uri_with_token(uri, token)
            .map_err(map_project_error)?
        else {
            return Ok(self.generic_definition(uri, span));
        };
        let tir = self
            .snapshot
            .tir_analysis_for_uri_with_token(uri, token)
            .map_err(map_project_error)?;
        if let Some(exact) = super::members::exact(self.snapshot, hir, tir, span, token)? {
            return Ok(
                super::ident_span::location(self.snapshot, exact.declaration).map(|l| {
                    DefinitionResult {
                        uri: l.uri,
                        range: l.range,
                    }
                }),
            );
        }
        if let Some(target) = super::assembly::definition(self.snapshot, hir.design(), span) {
            return Ok(
                super::ident_span::location(self.snapshot, target).map(|site| DefinitionResult {
                    uri: site.uri,
                    range: site.range,
                }),
            );
        }
        if let Some(definition) = hir.definition_at(span) {
            let Some(file) = self.snapshot.source_map().file(definition.span().source) else {
                return Ok(None);
            };
            let Some(range) = self.snapshot.source_map().utf16_range(definition.span()) else {
                return Ok(None);
            };
            return Ok(Some(DefinitionResult {
                uri: DocumentUri::new(file.uri()),
                range,
            }));
        }
        Ok(self.generic_definition(uri, span))
    }

    fn hover_at(
        &self,
        uri: &DocumentUri,
        utf16_position: SourcePosition,
        token: &CancellationToken,
    ) -> Result<Option<HoverResult>, QueryError> {
        let Some(span) = self.span_at(uri, utf16_position) else {
            return Ok(None);
        };
        let hir = self
            .snapshot
            .hir_analysis_for_uri_with_token(uri, token)
            .map_err(map_project_error)?;
        let tir = self
            .snapshot
            .tir_analysis_for_uri_with_token(uri, token)
            .map_err(map_project_error)?;
        if let Some(hir) = hir
            && let Some(exact) = super::members::exact(self.snapshot, hir, tir, span, token)?
        {
            return Ok(Some(HoverResult {
                contents: exact.description,
                range: self.snapshot.source_map().utf16_range(exact.span),
            }));
        }
        if let Some(tir) = tir
            && let Some(hover) = tir.hover_at(span)
        {
            return Ok(Some(HoverResult {
                contents: hover.text().to_string(),
                range: self.snapshot.source_map().utf16_range(hover.span()),
            }));
        }
        if let Some(hover) = self.generic_hover(uri, span) {
            return Ok(Some(hover));
        }
        let Some(hir) = hir else {
            return Ok(None);
        };
        let Some(hover) = hir.hover_at(span) else {
            return Ok(None);
        };
        Ok(Some(HoverResult {
            contents: hover.text().to_string(),
            range: self.snapshot.source_map().utf16_range(hover.span()),
        }))
    }

    fn completions_at(
        &self,
        uri: &DocumentUri,
        utf16_position: SourcePosition,
        token: &CancellationToken,
    ) -> Result<CompletionResult, QueryError> {
        let span = self.span_at(uri, utf16_position);
        let context = self.snapshot.file_by_uri(uri).and_then(|file| {
            let span = span?;
            let source = self.snapshot.source_map().file(file.source_id())?;
            CompletionAnalyzer::new(file.ast(), span, source.text()).analyze()
        });
        if let Some(span) = span {
            let collector = CompletionCollector::new(context.as_ref());
            if matches!(context, Some(CompletionContext::ImportPath)) {
                return Ok(ImportPathCompletion::new(self.snapshot, uri, span).complete());
            }
            let Some(hir) = self
                .snapshot
                .hir_analysis_for_uri_with_token(uri, token)
                .map_err(map_project_error)?
            else {
                return Ok(CompletionResult {
                    items: self
                        .snapshot
                        .file_by_uri(uri)
                        .map(|file| collector.ast_items(file.ast()))
                        .unwrap_or_default(),
                });
            };
            let tir = self
                .snapshot
                .tir_analysis_for_uri_with_token(uri, token)
                .map_err(map_project_error)?;
            if let Some(items) = super::assembly::complete(hir.design(), span) {
                return Ok(CompletionResult { items });
            }
            if let Some(items) =
                super::member_completion::complete(self.snapshot, uri, hir, tir, span)
            {
                return Ok(CompletionResult { items });
            }
            if matches!(context, Some(CompletionContext::Invalid)) {
                return Ok(CompletionResult::default());
            }
            if matches!(context, Some(CompletionContext::FieldAccess)) {
                return Ok(CompletionResult {
                    items: hir
                        .member_completion_items_at(span)
                        .into_iter()
                        .map(|item| CompletionItem {
                            detail: None,
                            insert_text: None,
                            label: item.label().to_string(),
                            kind: collector.kind_for(item.kind()),
                        })
                        .collect(),
                });
            }
            return Ok(CompletionResult {
                items: hir
                    .completion_items_at(span)
                    .into_iter()
                    .filter(|item| {
                        context
                            .as_ref()
                            .is_none_or(|context| context.accepts_semantic_kind(item.kind()))
                    })
                    .map(|item| CompletionItem {
                        detail: None,
                        insert_text: None,
                        label: item.label().to_string(),
                        kind: collector.kind_for(item.kind()),
                    })
                    .collect(),
            });
        }
        let mut items = Vec::new();
        if let Some(file) = self.snapshot.file_by_uri(uri) {
            items.extend(CompletionCollector::new(context.as_ref()).ast_items(file.ast()));
        }
        Ok(CompletionResult { items })
    }

    fn span_at(&self, uri: &DocumentUri, position: SourcePosition) -> Option<Span> {
        let file = self.snapshot.file_by_uri(uri)?;
        let source = self.snapshot.source_map().file(file.source_id())?;
        let offset = source.byte_offset_for_utf16_position(position);
        Some(Span::new_in(file.source_id(), offset, offset))
    }

    fn generic_definition(&self, uri: &DocumentUri, span: Span) -> Option<DefinitionResult> {
        let file = self.snapshot.file_by_uri(uri)?;
        let generic = GenericDefinitionResolver::new(span).resolve_file(file.ast())?;
        let range = self.snapshot.source_map().utf16_range(generic.span)?;
        Some(DefinitionResult {
            uri: file.uri().clone(),
            range,
        })
    }

    fn generic_hover(&self, uri: &DocumentUri, span: Span) -> Option<HoverResult> {
        let file = self.snapshot.file_by_uri(uri)?;
        let generic = GenericDefinitionResolver::new(span).resolve_file(file.ast())?;
        Some(HoverResult {
            contents: GenericParamHover::new(generic).contents(),
            range: self.snapshot.source_map().utf16_range(generic.span),
        })
    }
}

fn map_project_error(error: ProjectError) -> QueryError {
    match error {
        ProjectError::Cancelled => QueryError::Cancelled,
        other => unreachable!("query snapshots only surface cancellation, got {other}"),
    }
}

/// Protocol-neutral diagnostic queries for a session-owned [`Project`].
///
/// Narrower than [`AnalysisQueries`]: diagnostics only, implemented for
/// [`Project`](syl_session::Project).
///
/// # Main usage flow
///
/// ```text
///  Project::new(snapshot)
///         |
///         v
///  ProjectQueries
///         |
///     +---+---------------------------+
///     |                               |
///     v                               v
///  document_diagnostics(uri)   grouped_diagnostics()
///  diagnostics_for(uri)        all_document_diagnostics()
/// ```
pub trait ProjectQueries {
    fn all_document_diagnostics(&self) -> Vec<crate::DocumentDiagnostics>;

    fn grouped_diagnostics(&self) -> GroupedDiagnostics;

    fn document_diagnostics(&self, uri: &DocumentUri) -> Option<crate::DocumentDiagnostics>;

    fn diagnostics_for(&self, uri: &DocumentUri) -> Vec<crate::DiagnosticResult>;
}

impl ProjectQueries for Project {
    fn all_document_diagnostics(&self) -> Vec<crate::DocumentDiagnostics> {
        self.snapshot().all_document_diagnostics()
    }

    fn grouped_diagnostics(&self) -> GroupedDiagnostics {
        self.snapshot().grouped_diagnostics()
    }

    fn document_diagnostics(&self, uri: &DocumentUri) -> Option<crate::DocumentDiagnostics> {
        self.snapshot().document_diagnostics(uri)
    }

    fn diagnostics_for(&self, uri: &DocumentUri) -> Vec<crate::DiagnosticResult> {
        self.snapshot().diagnostics_for(uri)
    }
}

#[non_exhaustive]
struct CompletionCollector<'a> {
    context: Option<&'a CompletionContext>,
}

impl<'a> CompletionCollector<'a> {
    fn new(context: Option<&'a CompletionContext>) -> Self {
        Self { context }
    }

    fn kind_for(&self, kind: CompletionKind) -> CompletionItemKind {
        match kind {
            CompletionKind::Cell | CompletionKind::ExternCell | CompletionKind::Instance => {
                CompletionItemKind::Module
            }
            CompletionKind::Fn | CompletionKind::Map => CompletionItemKind::Function,
            CompletionKind::Enum | CompletionKind::Bundle | CompletionKind::Interface => {
                CompletionItemKind::Type
            }
            CompletionKind::Const | CompletionKind::Generic => CompletionItemKind::Constant,
            CompletionKind::Field | CompletionKind::View | CompletionKind::ViewField => {
                CompletionItemKind::Field
            }
            _ => CompletionItemKind::Keyword,
        }
    }

    fn ast_items(&self, file: &AstFile) -> Vec<CompletionItem> {
        file.items
            .iter()
            .filter_map(|item| match item {
                Item::Const(item)
                    if self.context.is_none_or(|context| {
                        context.accepts_item_kind(CompletionItemKind::Constant)
                    }) =>
                {
                    Some(CompletionItem {
                        detail: None,
                        insert_text: None,
                        label: item.name.clone(),
                        kind: CompletionItemKind::Constant,
                    })
                }
                Item::Fn(item)
                    if self.context.is_none_or(|context| {
                        context.accepts_item_kind(CompletionItemKind::Function)
                    }) =>
                {
                    Some(CompletionItem {
                        detail: None,
                        insert_text: None,
                        label: item.name.clone(),
                        kind: CompletionItemKind::Function,
                    })
                }
                Item::Map(item)
                    if self.context.is_none_or(|context| {
                        context.accepts_item_kind(CompletionItemKind::Function)
                    }) =>
                {
                    Some(CompletionItem {
                        detail: None,
                        insert_text: None,
                        label: item.name.clone(),
                        kind: CompletionItemKind::Function,
                    })
                }
                Item::Enum(item)
                    if self.context.is_none_or(|context| {
                        context.accepts_item_kind(CompletionItemKind::Type)
                    }) =>
                {
                    Some(CompletionItem {
                        detail: None,
                        insert_text: None,
                        label: item.name.clone(),
                        kind: CompletionItemKind::Type,
                    })
                }
                Item::Bundle(item)
                    if self.context.is_none_or(|context| {
                        context.accepts_item_kind(CompletionItemKind::Type)
                    }) =>
                {
                    Some(CompletionItem {
                        detail: None,
                        insert_text: None,
                        label: item.name.clone(),
                        kind: CompletionItemKind::Type,
                    })
                }
                Item::Interface(item)
                    if self.context.is_none_or(|context| {
                        context.accepts_item_kind(CompletionItemKind::Type)
                    }) =>
                {
                    Some(CompletionItem {
                        detail: None,
                        insert_text: None,
                        label: item.name.clone(),
                        kind: CompletionItemKind::Type,
                    })
                }
                Item::Cell(item) | Item::Cell(item)
                    if self.context.is_none_or(|context| {
                        context.accepts_item_kind(CompletionItemKind::Module)
                    }) =>
                {
                    Some(CompletionItem {
                        detail: None,
                        insert_text: None,
                        label: item.name.clone(),
                        kind: CompletionItemKind::Module,
                    })
                }
                Item::ExternCell(item)
                    if self.context.is_none_or(|context| {
                        context.accepts_item_kind(CompletionItemKind::Module)
                    }) =>
                {
                    Some(CompletionItem {
                        detail: None,
                        insert_text: None,
                        label: item.name.clone(),
                        kind: CompletionItemKind::Module,
                    })
                }
                Item::Use(_) | Item::Error(_) => None,
                _ => None,
            })
            .collect()
    }
}
