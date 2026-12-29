mod adapter;
mod cancellation;
mod diagnostics;
mod drc;
mod editor_adapter;
mod editor_handlers;
mod edits;
mod hardware;
mod mapping;
mod snapshot;
mod sync;
mod workspace;

use tower_lsp::lsp_types as editor_types;

use adapter::LspAdapter;
use cancellation::{CancellationRegistry, CancellationSlot};
use diagnostics::{LspDiagnosticPublication, LspDiagnosticState};
use drc::BackgroundDrcScheduler;
use std::{sync::Arc, time::Duration};
use syl_query::AnalysisQueries;
use syl_session::{
    AnalysisHost, AnalysisSnapshot, CancellationToken, DocumentUri, DocumentVersion, ProjectError,
};
use tokio::sync::Mutex;
use tower_lsp::{
    Client, LanguageServer, LspService, Server,
    jsonrpc::Result as LspResult,
    lsp_types::{
        CompletionOptions, CompletionParams, CompletionResponse, DidChangeTextDocumentParams,
        DidChangeWatchedFilesParams, DidCloseTextDocumentParams, DidOpenTextDocumentParams,
        DocumentSymbolParams, DocumentSymbolResponse, GotoDefinitionParams, GotoDefinitionResponse,
        Hover, HoverParams, InitializeParams, InitializeResult, OneOf, ServerCapabilities,
        TextDocumentSyncCapability, TextDocumentSyncKind, Url,
    },
};
use workspace::WorkspaceState;

#[derive(Debug)]
#[non_exhaustive]
pub struct SylLanguageServer {
    client: Client,
    no_std: bool,
    hardware_requests: bool,
    host: Arc<Mutex<AnalysisHost>>,
    diagnostics: Arc<Mutex<LspDiagnosticState>>,
    workspace: Arc<Mutex<WorkspaceState>>,
    drc_scheduler: Arc<BackgroundDrcScheduler>,
    cancellation_registry: Arc<CancellationRegistry>,
    adapter: LspAdapter,
}

impl SylLanguageServer {
    /// Constructs the backend for a standard tower-lsp router.
    ///
    /// Use [`Self::service`] to also register and advertise Syl-specific requests.
    pub fn new(client: Client) -> Self {
        Self::configured(client, false)
    }

    fn configured(client: Client, no_std: bool) -> Self {
        let config = syl_session::ProjectConfig::new().with_no_std(no_std);
        Self {
            client,
            no_std,
            hardware_requests: false,
            host: Arc::new(Mutex::new(AnalysisHost::with_config(config))),
            diagnostics: Arc::new(Mutex::new(LspDiagnosticState::new())),
            workspace: Arc::new(Mutex::new(WorkspaceState::default())),
            drc_scheduler: Arc::new(BackgroundDrcScheduler::new()),
            cancellation_registry: Arc::new(CancellationRegistry::new()),
            adapter: LspAdapter::new(),
        }
    }

    /// Builds the service and client socket used by the stdio runner.
    ///
    /// Pass the socket to [`tower_lsp::Server::new`] with your own transport.
    /// The service advertises `experimental.sylInspect` and handles `syl/inspect`.
    /// Set `no_std` to `true` to disable implicit standard library discovery.
    pub fn service(no_std: bool) -> (LspService<Self>, tower_lsp::ClientSocket) {
        LspService::build(|client| {
            let mut server = Self::configured(client, no_std);
            server.hardware_requests = true;
            server
        })
        .custom_method(hardware::METHOD, Self::inspect)
        .finish()
    }

    async fn analysis_snapshot_with_token(
        &self,
        token: &CancellationToken,
    ) -> Result<Arc<AnalysisSnapshot>, ProjectError> {
        self.drc_scheduler
            .snapshot(
                Arc::clone(&self.host),
                self.drc_scheduler.generation(),
                token.clone(),
            )
            .await
    }

    fn next_diagnostics_generation(&self) -> u64 {
        self.drc_scheduler
            .next_generation(&self.cancellation_registry)
    }

    async fn publish_project_error(&self, uri: Url, error: &ProjectError, generation: u64) {
        let publication = LspDiagnosticPublication::project_error(uri, error);
        let mut state = self.diagnostics.lock().await;
        if !self.drc_scheduler.is_current(generation) {
            return;
        }
        let publications = state.record_project_error(publication);
        for publication in publications {
            let (target_uri, diagnostics, version) = publication.into_parts();
            self.client
                .publish_diagnostics(target_uri, diagnostics, version)
                .await;
        }
    }
}

#[tower_lsp::async_trait]
impl LanguageServer for SylLanguageServer {
    async fn initialize(&self, params: InitializeParams) -> LspResult<InitializeResult> {
        let mut workspace = WorkspaceState::new(&params);
        workspace.no_std = self.no_std;
        let code_action_provider = workspace.verified_edits.then(edits::provider);
        // Configuration errors are retained and published after initialized,
        // when the client can receive notifications and watch for a repair.
        let _ = workspace.configure_host(&mut *self.host.lock().await);
        *self.workspace.lock().await = workspace;
        Ok(InitializeResult {
            capabilities: ServerCapabilities {
                text_document_sync: Some(TextDocumentSyncCapability::Kind(
                    TextDocumentSyncKind::INCREMENTAL,
                )),
                experimental: self.hardware_requests.then(hardware::capabilities),
                hover_provider: Some(tower_lsp::lsp_types::HoverProviderCapability::Simple(true)),
                definition_provider: Some(OneOf::Left(true)),
                document_symbol_provider: Some(OneOf::Left(true)),
                document_formatting_provider: Some(OneOf::Left(true)),
                code_action_provider,
                completion_provider: Some(CompletionOptions {
                    trigger_characters: Some(vec![".".into(), ":".into()]),
                    ..Default::default()
                }),
                references_provider: Some(OneOf::Left(true)),
                rename_provider: Some(OneOf::Right(editor_types::RenameOptions {
                    prepare_provider: Some(true),
                    work_done_progress_options: Default::default(),
                })),
                workspace_symbol_provider: Some(OneOf::Left(true)),
                inlay_hint_provider: Some(OneOf::Left(true)),
                semantic_tokens_provider: Some(
                    editor_types::SemanticTokensServerCapabilities::SemanticTokensOptions(
                        editor_types::SemanticTokensOptions {
                            legend: editor_adapter::semantic_tokens_legend(),
                            full: Some(editor_types::SemanticTokensFullOptions::Bool(true)),
                            range: None,
                            ..Default::default()
                        },
                    ),
                ),
                signature_help_provider: Some(editor_types::SignatureHelpOptions {
                    trigger_characters: Some(vec!["(".into(), ",".into(), ":".into()]),
                    retrigger_characters: Some(vec![",".into(), " ".into()]),
                    ..Default::default()
                }),
                ..ServerCapabilities::default()
            },
            server_info: Some(editor_types::ServerInfo {
                name: env!("CARGO_PKG_NAME").into(),
                version: Some(env!("CARGO_PKG_VERSION").into()),
            }),
        })
    }

    async fn initialized(&self, _params: tower_lsp::lsp_types::InitializedParams) {
        self.register_file_watchers().await;
        let (fallback_uri, error, generation) = {
            let workspace = self.workspace.lock().await;
            (
                workspace.error_uri(),
                workspace.configuration_error().cloned(),
                self.next_diagnostics_generation(),
            )
        };
        if let (Some(uri), Some(error)) = (fallback_uri.clone(), error) {
            self.publish_project_error(uri, &error, generation).await;
            return;
        }
        self.schedule_publish(fallback_uri, Duration::ZERO, generation);
    }

    async fn shutdown(&self) -> LspResult<()> {
        self.next_diagnostics_generation();
        Ok(())
    }

    async fn did_open(&self, params: DidOpenTextDocumentParams) {
        let uri = params.text_document.uri;
        let version = ClientDocumentVersion::new(params.text_document.version).into_project();
        let mut host = self.host.lock().await;
        let generation = self.next_diagnostics_generation();
        host.open_document(
            DocumentUri::new(uri.to_string()),
            params.text_document.text,
            version,
        );
        self.drc_scheduler.inputs_changed();
        drop(host);
        self.schedule_publish(Some(uri), Duration::ZERO, generation);
    }

    async fn did_change(&self, params: DidChangeTextDocumentParams) {
        let uri = params.text_document.uri;
        let version = ClientDocumentVersion::new(params.text_document.version).into_project();
        let edits =
            sync::to_text_document_edits(&mapping::LspMapper::new(), params.content_changes);
        let mut host = self.host.lock().await;
        let result = host.apply_document_changes_at_version(
            &DocumentUri::new(uri.as_str()),
            &edits,
            version,
        );
        // A stale notification must leave the current diagnostic tasks intact.
        if matches!(&result, Err(ProjectError::StaleDocumentVersion { .. })) {
            return;
        }
        let generation = self.next_diagnostics_generation();
        if result.is_ok() {
            self.drc_scheduler.inputs_changed();
        }
        drop(host);
        match result {
            Ok(_) => {}
            Err(error) => {
                self.publish_project_error(uri, &error, generation).await;
                return;
            }
        }
        self.schedule_publish(Some(uri), self.drc_scheduler.debounce_delay(), generation);
    }

    async fn did_close(&self, params: DidCloseTextDocumentParams) {
        let uri = params.text_document.uri;
        let mut host = self.host.lock().await;
        let generation = self.next_diagnostics_generation();
        host.close_document(&DocumentUri::new(uri.to_string()));
        self.drc_scheduler.inputs_changed();
        drop(host);
        self.schedule_publish(Some(uri), Duration::ZERO, generation);
    }

    async fn did_change_watched_files(&self, params: DidChangeWatchedFilesParams) {
        self.handle_watched_files(params).await;
    }

    async fn hover(&self, params: HoverParams) -> LspResult<Option<Hover>> {
        let uri = params.text_document_position_params.text_document.uri;
        let document_uri = DocumentUri::new(uri.to_string());
        let position = self
            .adapter
            .source_position(params.text_document_position_params.position);
        let token = self.cancellation_registry.replace(CancellationSlot::Hover);
        let snapshot = self
            .analysis_snapshot_with_token(&token)
            .await
            .map_err(|error| self.adapter.project_error(error))?;
        let Some(hover) = tokio::task::spawn_blocking(move || {
            snapshot.hover_at_with_token(&document_uri, position, &token)
        })
        .await
        .expect("hover worker must finish without panicking")
        .map_err(|error| self.adapter.query_error(error))?
        else {
            return Ok(None);
        };
        Ok(Some(self.adapter.hover(hover)))
    }

    async fn goto_definition(
        &self,
        params: GotoDefinitionParams,
    ) -> LspResult<Option<GotoDefinitionResponse>> {
        let uri = params.text_document_position_params.text_document.uri;
        let document_uri = DocumentUri::new(uri.to_string());
        let position = self
            .adapter
            .source_position(params.text_document_position_params.position);
        let token = self
            .cancellation_registry
            .replace(CancellationSlot::Definition);
        let snapshot = self
            .analysis_snapshot_with_token(&token)
            .await
            .map_err(|error| self.adapter.project_error(error))?;
        let Some(definition) = tokio::task::spawn_blocking(move || {
            snapshot.definition_at_with_token(&document_uri, position, &token)
        })
        .await
        .expect("definition worker must finish without panicking")
        .map_err(|error| self.adapter.query_error(error))?
        else {
            return Ok(None);
        };
        Ok(self.adapter.definition(definition))
    }

    async fn formatting(
        &self,
        params: editor_types::DocumentFormattingParams,
    ) -> LspResult<Option<Vec<editor_types::TextEdit>>> {
        let uri = DocumentUri::new(params.text_document.uri.to_string());
        let edit = self
            .editor_query(CancellationSlot::Formatting, move |snapshot, _| {
                Ok(syl_query::format_document(snapshot, &uri))
            })
            .await?;
        Ok(Some(
            edit.into_iter()
                .map(|edit| editor_types::TextEdit {
                    range: mapping::LspMapper::new().range(edit.range),
                    new_text: edit.new_text,
                })
                .collect(),
        ))
    }

    async fn completion(&self, params: CompletionParams) -> LspResult<Option<CompletionResponse>> {
        let uri = params.text_document_position.text_document.uri;
        let position = params.text_document_position.position;
        let document_uri = DocumentUri::new(uri.to_string());
        let position = self.adapter.source_position(position);
        let token = self
            .cancellation_registry
            .replace(CancellationSlot::Completion);
        let snapshot = self
            .analysis_snapshot_with_token(&token)
            .await
            .map_err(|error| self.adapter.project_error(error))?;
        let completions = tokio::task::spawn_blocking(move || {
            snapshot.completions_at_with_token(&document_uri, position, &token)
        })
        .await
        .expect("completion worker must finish without panicking")
        .map_err(|error| self.adapter.query_error(error))?;
        Ok(Some(self.adapter.completion(completions)))
    }

    async fn document_symbol(
        &self,
        params: DocumentSymbolParams,
    ) -> LspResult<Option<DocumentSymbolResponse>> {
        let uri = params.text_document.uri;
        let document_uri = DocumentUri::new(uri.to_string());
        let token = CancellationToken::new();
        let snapshot = self
            .analysis_snapshot_with_token(&token)
            .await
            .map_err(|error| self.adapter.project_error(error))?;
        let symbols = tokio::task::spawn_blocking(move || snapshot.symbols(&document_uri))
            .await
            .expect("symbol worker must finish without panicking");
        Ok(Some(self.adapter.document_symbols(symbols)))
    }

    async fn code_action(
        &self,
        params: editor_types::CodeActionParams,
    ) -> LspResult<Option<editor_types::CodeActionResponse>> {
        self.preview_edits(params).await.map(Some)
    }

    async fn references(
        &self,
        params: editor_types::ReferenceParams,
    ) -> LspResult<Option<Vec<editor_types::Location>>> {
        self.handle_references(params).await
    }

    async fn prepare_rename(
        &self,
        params: editor_types::TextDocumentPositionParams,
    ) -> LspResult<Option<editor_types::PrepareRenameResponse>> {
        self.handle_prepare_rename(params).await
    }

    async fn rename(
        &self,
        params: editor_types::RenameParams,
    ) -> LspResult<Option<editor_types::WorkspaceEdit>> {
        self.handle_rename(params).await
    }

    async fn symbol(
        &self,
        params: editor_types::WorkspaceSymbolParams,
    ) -> LspResult<Option<Vec<editor_types::SymbolInformation>>> {
        self.handle_symbol(params).await
    }

    async fn inlay_hint(
        &self,
        params: editor_types::InlayHintParams,
    ) -> LspResult<Option<Vec<editor_types::InlayHint>>> {
        self.handle_inlay_hint(params).await
    }

    async fn semantic_tokens_full(
        &self,
        params: editor_types::SemanticTokensParams,
    ) -> LspResult<Option<editor_types::SemanticTokensResult>> {
        self.handle_semantic_tokens_full(params).await
    }

    async fn signature_help(
        &self,
        params: editor_types::SignatureHelpParams,
    ) -> LspResult<Option<editor_types::SignatureHelp>> {
        self.handle_signature_help(params).await
    }
}

#[derive(Debug)]
#[non_exhaustive]
pub struct SylLspServerRunner {
    transport: LspServerTransport,
    no_std: bool,
}

impl SylLspServerRunner {
    pub fn new() -> Self {
        Self::stdio()
    }

    pub fn stdio() -> Self {
        Self {
            transport: LspServerTransport::Stdio,
            no_std: false,
        }
    }

    /// Disable implicit standard library discovery for this server and its workspaces.
    pub fn with_no_std(mut self, no_std: bool) -> Self {
        self.no_std = no_std;
        self
    }

    pub async fn serve(&self) {
        match self.transport {
            LspServerTransport::Stdio => self.serve_stdio().await,
        }
    }

    async fn serve_stdio(&self) {
        let stdin = tokio::io::stdin();
        let stdout = tokio::io::stdout();
        let (service, socket) = SylLanguageServer::service(self.no_std);
        Server::new(stdin, stdout, socket).serve(service).await;
    }
}

impl Default for SylLspServerRunner {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
enum LspServerTransport {
    Stdio,
}

#[derive(Clone, Copy, Debug)]
struct ClientDocumentVersion {
    raw: i32,
}

impl ClientDocumentVersion {
    fn new(raw: i32) -> Self {
        Self { raw }
    }

    fn into_project(self) -> DocumentVersion {
        match u64::try_from(self.raw) {
            Ok(value) => DocumentVersion::new(value),
            Err(_) => DocumentVersion::zero(),
        }
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod protocol_tests;
