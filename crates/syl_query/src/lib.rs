mod editor;
mod error;
pub mod hardware;
mod navigation;
mod snapshot;

#[cfg(test)]
mod tests;

pub use error::QueryError;
pub use navigation::{
    CompletionItem, CompletionItemKind, CompletionResult, DefinitionResult, DiagnosticPackage,
    DiagnosticRelatedResult, DiagnosticResult, DiagnosticStage, DocumentDiagnostics,
    DocumentSymbolKind, DocumentSymbolResult, GroupedDiagnostics, HoverResult, PackageDiagnostics,
    StageDiagnostics,
};
pub use snapshot::{AnalysisQueries, ProjectQueries};

pub use editor::{
    InlayHintKind, InlayHintResult, LocationResult, ParameterInfoResult, PrepareRenameResult,
    SemanticTokenKind, SemanticTokenModifier, SemanticTokenResult, SignatureHelpResult,
    SignatureInfoResult, TextEditResult, WorkspaceEditResult, WorkspaceSymbolResult,
};
pub use snapshot::EditorQueries;

/// A whole-document edit against the current overlay, if layout would change.
pub fn format_document(
    snapshot: &syl_session::AnalysisSnapshot,
    uri: &syl_session::DocumentUri,
) -> Option<TextEditResult> {
    let id = snapshot.file_by_uri(uri)?.source_id();
    let source = snapshot.source_map().file(id)?;
    let new_text = syl_syntax::format_source(source.text());
    if new_text == source.text() {
        return None;
    }
    Some(TextEditResult {
        range: source.utf16_range(syl_span::Span::new_in(id, 0, source.text().len()))?,
        new_text,
    })
}
