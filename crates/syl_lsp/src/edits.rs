//! Opt-in quick fixes request an editor preview. Never send an immediately
//! applicable WorkspaceEdit or a preferred automatic action.
use crate::{SylLanguageServer, cancellation::CancellationSlot, mapping::LspMapper};
use syl_session::{AnalysisSnapshot, CancellationToken, DocumentOrigin, DocumentUri};
use tower_lsp::{
    jsonrpc::{Error, Result},
    lsp_types::{
        CodeAction, CodeActionKind, CodeActionOptions, CodeActionOrCommand, CodeActionParams,
        CodeActionProviderCapability, CodeActionResponse, Command, Diagnostic, NumberOrString,
    },
};

const CODE: &str = "E_MIDDLE_DUPLICATE_HARDWARE_DRIVER";
const PREVIEW: &str = "syl.previewVerifiedEdit";

pub(super) fn provider() -> CodeActionProviderCapability {
    CodeActionOptions {
        code_action_kinds: Some(vec![CodeActionKind::QUICKFIX]),
        ..Default::default()
    }
    .into()
}

impl SylLanguageServer {
    pub(super) async fn preview_edits(
        &self,
        params: CodeActionParams,
    ) -> Result<CodeActionResponse> {
        let uri = &params.text_document.uri;
        if uri.scheme() != "file"
            || !self.workspace.lock().await.verified_edits
            || params.context.only.as_ref().is_some_and(|kinds| {
                !kinds.contains(&CodeActionKind::QUICKFIX)
                    && !kinds.contains(&CodeActionKind::EMPTY)
            })
        {
            return Ok(Vec::new());
        }
        // Avoid full elaboration when a client requests actions on every
        // cursor move. The supplied diagnostic only selects the request.
        let mut matching = params.context.diagnostics.into_iter().filter(|d| {
            matches!(&d.code, Some(NumberOrString::String(code)) if code == CODE)
                && d.range.start <= params.range.end
                && params.range.start <= d.range.end
        });
        let (Some(diagnostic), None) = (matching.next(), matching.next()) else {
            return Ok(Vec::new());
        };
        let uri = DocumentUri::new(uri.to_string());
        self.editor_request(CancellationSlot::Edits, move |snapshot, token| {
            preview(snapshot, &token, &uri, diagnostic)
        })
        .await
    }
}

fn preview(
    snapshot: &AnalysisSnapshot,
    token: &CancellationToken,
    uri: &DocumentUri,
    diagnostic: Diagnostic,
) -> Result<CodeActionResponse> {
    let Some(file) = snapshot.file_by_uri(uri) else {
        return Ok(Vec::new());
    };
    if file.origin() != &DocumentOrigin::Overlay || file.version().get() == 0 {
        return Ok(Vec::new());
    }
    let mapper = LspMapper::new();
    let Some(edit) = snapshot
        .diagnostic_edit(token)
        .map_err(|e| mapper.project_error(e))?
    else {
        return Ok(Vec::new());
    };
    if edit.uri() != uri.as_str() || diagnostic.range != mapper.range(edit.diagnostic_range()) {
        return Ok(Vec::new());
    }
    let (_, output) = edit.target();
    let title =
        format!("Preview removal of duplicate drive to {output} and verify with a test plan");
    let candidate = serde_json::to_value(&edit).map_err(|_| Error::internal_error())?;
    Ok(vec![CodeActionOrCommand::CodeAction(CodeAction {
        title: title.clone(),
        kind: Some(CodeActionKind::QUICKFIX),
        diagnostics: Some(vec![diagnostic]),
        command: Some(Command {
            title,
            command: PREVIEW.into(),
            arguments: Some(vec![candidate]),
        }),
        ..Default::default()
    })])
}

#[cfg(test)]
mod tests;
