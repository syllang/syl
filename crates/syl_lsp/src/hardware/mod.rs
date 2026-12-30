//! Protocol adapter for the same package-scoped inspection used by the CLI.
use crate::{
    SylLanguageServer, cancellation::CancellationSlot, mapping::LspMapper, snapshot::EditorSnapshot,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::Arc;
use syl_query::{DocumentSymbolKind, EditorQueries};
use syl_session::{
    AnalysisSnapshot, CancellationToken, DocumentOrigin, DocumentUri,
    hardware::{
        Bindings, DocumentPage, DocumentTarget, FOCUS_SCHEMA_VERSION, FocusedInspection,
        HardwareError, InspectOptions, Inspection, MAX_PAGE_SIZE, PageInfo, PageRequest,
        ParamValue, SCHEMA_VERSION,
    },
};
use syl_span::Span;
use tower_lsp::{
    jsonrpc::{Error, ErrorCode, Result},
    lsp_types::{OptionalVersionedTextDocumentIdentifier, Position},
};

pub(super) const METHOD: &str = "syl/inspect";

pub(super) fn capabilities() -> Value {
    json!({
        "sylInspect": {"method": METHOD, "version": SCHEMA_VERSION},
        "sylInspectInstance": {"method": METHOD, "version": syl_session::instance::SCHEMA_VERSION},
        "sylInspectFocus": {"method": METHOD, "version": FOCUS_SCHEMA_VERSION, "maxPageSize": MAX_PAGE_SIZE},
    })
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct InspectParams {
    text_document: OptionalVersionedTextDocumentIdentifier,
    position: Option<Position>,
    signal: Option<String>,
    #[serde(default)]
    focus: bool,
    page_size: Option<usize>,
    cursor: Option<String>,
    top: Option<String>,
    instance: Option<syl_session::instance::Instance>,
    #[serde(default)]
    parameters: BTreeMap<String, Parameter>,
    max_depth: Option<usize>,
    max_paths: Option<usize>,
}

// Match the inspection schema. Strings preserve full-width natural numbers
// across JSON clients whose native numbers have only 53 bits of precision.
#[derive(Deserialize)]
#[serde(untagged)]
enum Parameter {
    Bool(bool),
    Nat(String),
}

impl Parameter {
    fn binding(self, name: &str) -> Result<ParamValue> {
        match self {
            Self::Bool(value) => Ok(ParamValue::Bool(value)),
            Self::Nat(value) => value.parse::<u64>().map(ParamValue::Nat).map_err(|_| {
                Error::invalid_params(format!("Expected an unsigned decimal string for {name}"))
            }),
        }
    }
}

/// A declaration can belong to many elaborated instances. Never silently
/// substitute the first matching instance, or an entire design on a cursor miss.
#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub(super) enum InspectReply {
    ChooseTop {
        candidates: Vec<String>,
    },
    ChooseSignal {
        candidates: Vec<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        page: Option<PageInfo>,
    },
    NoSignal,
    Inspection {
        inspection: Report,
    },
}

#[derive(Serialize)]
#[serde(untagged)]
pub(super) enum Report {
    Full(Box<Inspection>),
    Focused(Box<FocusedInspection>),
}

impl SylLanguageServer {
    pub(super) async fn inspect(&self, params: InspectParams) -> Result<InspectReply> {
        if params.position.is_some() && params.signal.is_some() {
            return Err(Error::invalid_params("Pass either position or signal"));
        }
        if params.focus && params.signal.is_none() && params.position.is_none() {
            return Err(Error::invalid_params("Focus requires a signal or position"));
        }
        if params.page_size.is_some() && !params.focus {
            return Err(Error::invalid_params("pageSize requires focus"));
        }
        if let Some(size) = params.page_size
            && !(1..=MAX_PAGE_SIZE).contains(&size)
        {
            return Err(Error::invalid_params(format!(
                "pageSize must be in 1..={MAX_PAGE_SIZE}"
            )));
        }
        if params.cursor.is_some() && params.page_size.is_none() {
            return Err(Error::invalid_params("cursor requires pageSize"));
        }
        let scheduler = Arc::clone(&self.drc_scheduler);
        self.editor_request(CancellationSlot::Hardware, move |snapshot, token| {
            let published = scheduler
                .published(snapshot)
                .ok_or_else(Error::request_cancelled)?;
            let result = params.run(&published, &token);
            // A host mutation can retire a snapshot without advancing the
            // diagnostic generation a second time.
            if scheduler.published(snapshot).is_none() {
                return Err(Error::request_cancelled());
            }
            result
        })
        .await
    }
}

impl InspectParams {
    fn run(
        mut self,
        published: &EditorSnapshot,
        token: &CancellationToken,
    ) -> Result<InspectReply> {
        let snapshot = &published.analysis;
        let uri = DocumentUri::new(self.text_document.uri.as_str());
        let file = snapshot.file_by_uri(&uri).ok_or_else(|| {
            Error::invalid_params("The requested document is outside the Syl project")
        })?;
        if let Some(version) = self.text_document.version
            && (file.origin() != &DocumentOrigin::Overlay
                || u64::try_from(version) != Ok(file.version().get()))
        {
            return Err(Error::content_modified());
        }
        let position = self
            .position
            .map(|cursor| LspMapper::new().source_position(cursor));
        if let Some(position) = position {
            // A clamped offset inside a multiline span could select unrelated
            // hardware. Require a real UTF-16 boundary in this revision.
            let source = snapshot
                .source_map()
                .file(file.source_id())
                .ok_or_else(Error::internal_error)?;
            let offset = source.byte_offset_for_utf16_position(position);
            let span = Span::new_in(file.source_id(), offset, offset);
            if source.utf16_range(span).map(|range| range.start) != Some(position) {
                return Err(Error::invalid_params("Invalid UTF-16 cursor position"));
            }
        }
        let mut parameters = Bindings::new();
        for (name, value) in self.parameters {
            let binding = value.binding(&name)?;
            parameters.insert(name, binding);
        }
        if let Some(saved) = &self.instance {
            if self.top.is_some() || !parameters.is_empty() {
                return Err(Error::invalid_params("Cannot override a saved instance"));
            }
            let target = syl_query::hardware::inspection_target(snapshot, saved).map_err(
                |error| match error {
                    syl_session::instance::InstanceError::Mismatch(_) => Error::content_modified(),
                    _ => Error::invalid_params(error.to_string()),
                },
            )?;
            self.top = Some(target.top().to_owned());
            parameters = target.parameters().clone();
        }
        let mut index = published.index_for(&uri, self.top.as_deref(), &parameters, token);
        // After following a link into an imported cell, the selected top may
        // live in a parent package. Re-anchor at that declaration without
        // elaborating unrelated packages or changing the cursor document.
        if let Err(HardwareError::UnknownTop { name }) = &index {
            let candidates = top_documents(snapshot, name, token)?;
            if candidates.len() > 1 {
                if self.cursor.is_some() {
                    return Err(Error::content_modified());
                }
                return Ok(InspectReply::ChooseTop {
                    candidates: candidates.into_keys().collect(),
                });
            }
            if let Some(parent) = candidates.values().next() {
                index = published.index_for(parent, Some(name), &parameters, token);
            }
        }
        let index = match index {
            Ok(index) => index,
            Err(HardwareError::AmbiguousTop { candidates, .. }) => {
                if self.cursor.is_some() {
                    return Err(Error::content_modified());
                }
                return Ok(InspectReply::ChooseTop { candidates });
            }
            Err(error) => return Err(hardware_error(error)),
        };
        let mut options = InspectOptions::default();
        if let Some(depth) = self.max_depth {
            options.max_depth = depth;
        }
        if let Some(paths) = self.max_paths {
            options.max_paths = paths;
        }
        if let Some(size) = self.page_size {
            options.signal = self.signal;
            let page = PageRequest {
                size,
                cursor: self.cursor.as_deref(),
            };
            let target = DocumentTarget {
                uri: &uri,
                position,
            };
            return index
                .inspect_document_page(target, &options, page, token)
                .map_err(hardware_error)
                .and_then(page_reply);
        }
        options.signal = if let Some(position) = position {
            let signals = index.signals_at(&uri, position);
            match signals.as_slice() {
                [] => return Ok(InspectReply::NoSignal),
                [signal] => Some((*signal).to_owned()),
                _ => {
                    let candidates = signals.into_iter().map(str::to_owned).collect();
                    return Ok(InspectReply::ChooseSignal {
                        candidates,
                        page: None,
                    });
                }
            }
        } else {
            self.signal
        };
        let inspection = if self.focus {
            Report::Focused(Box::new(
                index
                    .inspect_focused(&options, token)
                    .map_err(hardware_error)?,
            ))
        } else {
            Report::Full(Box::new(
                index.inspect(&options, token).map_err(hardware_error)?,
            ))
        };
        Ok(InspectReply::Inspection { inspection })
    }
}

fn page_reply(result: DocumentPage) -> Result<InspectReply> {
    match result {
        DocumentPage::Inspection(inspection) => Ok(InspectReply::Inspection {
            inspection: Report::Focused(inspection),
        }),
        DocumentPage::Candidates { candidates, page } => {
            if candidates.is_empty() {
                Ok(InspectReply::NoSignal)
            } else {
                Ok(InspectReply::ChooseSignal {
                    candidates,
                    page: Some(page),
                })
            }
        }
        _ => Err(Error::internal_error()),
    }
}

fn top_documents(
    snapshot: &AnalysisSnapshot,
    top: &str,
    token: &CancellationToken,
) -> Result<BTreeMap<String, DocumentUri>> {
    let name = top.rsplit('.').next().unwrap_or(top);
    let symbols = snapshot
        .workspace_symbols_with_token(name, token)
        .map_err(crate::editor_adapter::query_error)?;
    let mut candidates = BTreeMap::new();
    for symbol in symbols {
        if symbol.kind != DocumentSymbolKind::Module || symbol.name != name {
            continue;
        }
        let path = match symbol.container_name {
            Some(container) if !container.is_empty() => format!("{container}.{name}"),
            _ => symbol.name,
        };
        if top == name || top == path {
            candidates.insert(path, symbol.location.uri);
        }
    }
    Ok(candidates)
}

fn hardware_error(error: HardwareError) -> Error {
    match error {
        HardwareError::Cancelled => Error::request_cancelled(),
        HardwareError::StaleCursor => Error::content_modified(),
        HardwareError::UnknownTop { .. }
        | HardwareError::InvalidCursor
        | HardwareError::MissingSignal
        | HardwareError::UnknownSignal { .. }
        | HardwareError::InvalidLimit { .. } => Error::invalid_params(error.to_string()),
        _ => request_failed(error),
    }
}

pub(super) fn request_failed(error: impl std::fmt::Display) -> Error {
    Error {
        // LSP RequestFailed, e.g. the project failed to load or elaborate.
        code: ErrorCode::ServerError(-32803),
        message: error.to_string().into(),
        data: None,
    }
}

#[cfg(test)]
mod tests;
