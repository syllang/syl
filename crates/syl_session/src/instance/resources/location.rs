use super::InstanceError;
use crate::AnalysisSnapshot;
use syl_hw::HwSelection;
use syl_span::{Diagnostic, Span};
use syl_syntax::AstNodeKind;

/// Point an image error at the attribute, even when the memory statement starts
/// on a later line. Fall back to the HWIR origin for synthetic declarations.
pub fn image_diagnostic(
    snapshot: &AnalysisSnapshot,
    memory: Span,
    message: impl Into<String>,
) -> Diagnostic {
    let span = attribute(snapshot, memory).unwrap_or(memory);
    Diagnostic::new(span, message)
        .with_source("syl_session")
        .with_code("E_RESOURCE")
}

fn attribute(snapshot: &AnalysisSnapshot, memory: Span) -> Option<Span> {
    let file = snapshot
        .files()
        .iter()
        .find(|f| f.source_id() == memory.source)?;
    let text = snapshot.source_map().file(memory.source)?.text();
    let index = file.ast_node_index();
    let parent = index.find_by_span(memory)?.id();
    index
        .nodes()
        .iter()
        .filter(|n| n.parent() == Some(parent) && n.kind() == AstNodeKind::Attribute)
        .map(|n| n.span())
        .find(|s| {
            text.get(s.start..s.end)
                .and_then(|a| a.strip_prefix('@'))
                .is_some_and(|a| a.trim_start().starts_with("mem_init_file"))
        })
}

pub(super) fn problem(
    snapshot: &AnalysisSnapshot,
    selection: &HwSelection<'_>,
    declared: &str,
    message: String,
) -> InstanceError {
    if let Some(origin) = selection.memory_init_origin(declared) {
        let memory = Span::new_in(origin.source(), origin.span_start(), origin.span_end());
        InstanceError::Diagnostic(Box::new(image_diagnostic(snapshot, memory, message)))
    } else {
        InstanceError::Invalid(message)
    }
}
