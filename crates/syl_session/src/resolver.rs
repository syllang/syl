use crate::{
    AnalysisSnapshot, CancellationToken, DocumentUri, Project, ProjectConfig, ProjectError,
    SourceDocument,
    collector::SylFileCollector,
    import_resolver::ImportResolver,
    manifest::ImportScope,
    query::{FileSpec, PublishStaging, QueryStore, catch_query},
    snapshot::AnalysisFile,
    snapshot::AnalysisFileInput,
    snapshot::ResolvedSnapshot,
    snapshot::WorkspaceSnapshot,
    vfs::FsVfs,
};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::{Path, PathBuf};
use syl_sema::OpaqueSummaryTable;
use syl_span::{Diagnostic, SourceId, SourceMap, Span};
use syl_syntax::{AstFile, Item};

#[cfg(test)]
#[path = "resolver_test.rs"]
mod resolver_test;

#[derive(Debug)]
#[non_exhaustive]
pub struct ProjectResolver<V = FsVfs>
where
    V: crate::vfs::Vfs,
{
    import_resolver: ImportResolver<V>,
}

impl ProjectResolver<FsVfs> {
    pub fn new() -> Self {
        Self::with_config(ProjectConfig::new())
    }

    pub fn with_config(config: ProjectConfig) -> Self {
        Self::with_vfs(config, FsVfs)
    }
}

impl Default for ProjectResolver<FsVfs> {
    fn default() -> Self {
        Self::new()
    }
}

impl<V> ProjectResolver<V>
where
    V: crate::vfs::Vfs,
{
    pub fn with_vfs(config: ProjectConfig, vfs: V) -> Self {
        Self {
            import_resolver: ImportResolver::with_vfs(config, vfs),
        }
    }

    pub(crate) fn reconfigure(&mut self, config: ProjectConfig) {
        self.import_resolver.reconfigure(config);
    }

    pub fn config(&self) -> &ProjectConfig {
        self.import_resolver.config()
    }

    pub fn load(&self, inputs: &[PathBuf]) -> Result<Project, ProjectError> {
        self.load_with_token(inputs, &CancellationToken::new())
    }

    pub fn load_with_token(
        &self,
        inputs: &[PathBuf],
        token: &CancellationToken,
    ) -> Result<Project, ProjectError> {
        let mut input_paths = Vec::new();
        {
            let mut collector = SylFileCollector::new(&mut input_paths, &self.config().packages);
            for input in inputs {
                collector.collect(input)?;
            }
        }
        self.load_paths_with_token(input_paths, token)
    }

    pub fn load_paths(&self, paths: Vec<PathBuf>) -> Result<Project, ProjectError> {
        self.load_paths_with_token(paths, &CancellationToken::new())
    }

    pub fn load_paths_with_token(
        &self,
        paths: Vec<PathBuf>,
        token: &CancellationToken,
    ) -> Result<Project, ProjectError> {
        let mut query = QueryStore::new();
        let opaque = OpaqueSummaryTable::new();
        let resolved =
            self.snapshot_into_query((paths, &BTreeMap::new()), &mut query, &opaque, token)?;
        Ok(Project::new(AnalysisSnapshot::from_query(
            query.generation(),
            query.inflight(),
            resolved,
        )))
    }

    pub(crate) fn snapshot_into_query(
        &self,
        inputs: (Vec<PathBuf>, &BTreeMap<DocumentUri, SourceDocument>),
        query: &mut QueryStore,
        opaque: &OpaqueSummaryTable,
        token: &CancellationToken,
    ) -> Result<ResolvedSnapshot, ProjectError> {
        let (paths, overlays) = inputs;
        query.resolve_and_publish(opaque, |staging| {
            catch_query(token, || {
                SnapshotAssembler::new(self, paths, overlays).build_with_staging(staging, token)
            })?
        })
    }
}

/// Application service that turns project inputs into one immutable snapshot.
///
/// The resolver supplies policy and infrastructure. The assembler owns the
/// short-lived build state (queues, de-duplication, source map and diagnostics)
/// so the resolver itself remains a reusable service rather than a mutable
/// procedure with a large parameter list.
struct SnapshotAssembler<'resolver, 'inputs, V>
where
    V: crate::vfs::Vfs,
{
    resolver: &'resolver ProjectResolver<V>,
    roots: Vec<PathBuf>,
    overlays: &'inputs BTreeMap<DocumentUri, SourceDocument>,
    overlay_imports: OverlayImportCatalog,
    queued_paths: VecDeque<PathBuf>,
    queued_overlays: VecDeque<DocumentUri>,
    seen: BTreeSet<DocumentUri>,
    source_map: SourceMap,
    files: Vec<AnalysisFile>,
    diagnostics: Vec<Diagnostic>,
}

impl<'resolver, 'inputs, V> SnapshotAssembler<'resolver, 'inputs, V>
where
    V: crate::vfs::Vfs,
{
    fn new(
        resolver: &'resolver ProjectResolver<V>,
        roots: Vec<PathBuf>,
        overlays: &'inputs BTreeMap<DocumentUri, SourceDocument>,
    ) -> Self {
        let queued_overlays = overlays.keys().cloned().collect();
        Self {
            resolver,
            queued_paths: roots.clone().into(),
            roots,
            overlays,
            overlay_imports: OverlayImportCatalog::from_documents(overlays),
            queued_overlays,
            seen: BTreeSet::new(),
            source_map: SourceMap::new(),
            files: Vec::new(),
            diagnostics: Vec::new(),
        }
    }

    fn build_with_staging(
        mut self,
        staging: &mut PublishStaging<'_>,
        token: &CancellationToken,
    ) -> Result<ResolvedSnapshot, ProjectError> {
        Self::ensure_active(token)?;
        while !self.queued_paths.is_empty() || !self.queued_overlays.is_empty() {
            Self::ensure_active(token)?;
            if let Some(path) = self.queued_paths.pop_front() {
                self.visit_path(path, staging)?;
            } else if let Some(uri) = self.queued_overlays.pop_front() {
                self.visit_overlay(uri, staging);
            }
        }
        Self::ensure_active(token)?;
        let workspace = WorkspaceSnapshot::collect(self.roots, &self.files);
        Ok(ResolvedSnapshot::new(
            self.source_map,
            self.files,
            self.diagnostics,
            workspace,
        ))
    }

    fn visit_path(
        &mut self,
        path: PathBuf,
        staging: &mut PublishStaging<'_>,
    ) -> Result<(), ProjectError> {
        let path = self.normalize_path(path)?;
        let uri = DocumentUri::from_file_path(&path);
        if !self.seen.insert(uri.clone()) {
            return Ok(());
        }
        let document = self.load_document(path, uri)?;
        self.add_document(document, staging);
        Ok(())
    }

    fn visit_overlay(&mut self, uri: DocumentUri, staging: &mut PublishStaging<'_>) {
        if !self.seen.insert(uri.clone()) {
            return;
        }
        if let Some(document) = self.overlays.get(&uri) {
            self.add_document(document.clone(), staging);
        }
    }

    fn add_document(&mut self, document: SourceDocument, staging: &mut PublishStaging<'_>) {
        let uri = document.uri().as_str();
        let source_id = match self.resolver.import_resolver.embedded_source(&document) {
            Some(asset) => self
                .source_map
                .add_embedded_file(uri, &asset.uri, asset.text),
            None => self.source_map.add_file(uri, document.text()),
        };
        let (module_path, mut module_diagnostics) =
            ModulePath::for_document(self.resolver, &document, source_id);
        let module_path = module_path.into_parts();
        let scope = self
            .resolver
            .config()
            .packages
            .scope(document.path())
            .clone();
        let (input, parsed) = staging.stage_and_parse(&FileSpec {
            uri: document.uri().as_str().to_string(),
            text: document.text().to_string(),
            source_id: source_id.get() as u32,
            module_path: module_path.clone(),
            scope: scope.clone(),
            version: document.version().get(),
        });
        self.diagnostics.extend(parsed.diagnostics.iter().cloned());
        self.diagnostics.append(&mut module_diagnostics);
        let scope = self.queue_imports(document.uri(), &scope, &parsed.file);
        staging.bind_imports(input, &scope);
        self.files.push(AnalysisFile::new(AnalysisFileInput {
            source_id,
            path: document.path().map(Path::to_path_buf),
            uri: document.uri().clone(),
            version: document.version(),
            origin: document.origin().clone(),
            module_path,
            scope,
            parsed,
        }));
    }

    fn load_document(
        &self,
        path: PathBuf,
        uri: DocumentUri,
    ) -> Result<SourceDocument, ProjectError> {
        if let Some(document) = self.overlays.get(&uri) {
            return Ok(document.clone());
        }
        let source = self.resolver.import_resolver.vfs().read_to_string(&path)?;
        self.resolver
            .config()
            .packages
            .verify_source(&path, &source)?;
        Ok(SourceDocument::from_disk(path, source))
    }

    fn queue_imports(
        &mut self,
        importer: &DocumentUri,
        scope: &ImportScope,
        file: &AstFile,
    ) -> ImportScope {
        let mut bound = scope.clone();
        for item in &file.items {
            let Item::Use(item) = item else { continue };
            match self
                .resolver
                .import_resolver
                .resolve_in(scope, &item.path, |path| {
                    self.overlay_imports.contains(path)
                }) {
                Ok(Some(path)) => {
                    let config = self.resolver.config();
                    if !scope.local_only()
                        && config
                            .package_roots()
                            .iter()
                            .any(|root| path.starts_with(root))
                        && config.packages.module(&path).is_none()
                    {
                        let real = self.resolver.import_resolver.vfs().canonicalize(&path);
                        if let Some(module) =
                            ModulePath::for_path(self.resolver, real.as_deref().unwrap_or(&path))
                        {
                            bound.bind_legacy(&item.path, module.into_parts());
                        }
                    }
                    self.queued_paths.push_back(path)
                }
                Err(reason) => self.diagnostics.push(
                    Diagnostic::new(
                        item.span,
                        format!("import `{}` is not visible: {reason}", item.path.join(".")),
                    )
                    .with_code("E_IMPORT_VISIBILITY")
                    .with_source("syl_session"),
                ),
                Ok(None) => self.diagnostics.push(
                    Diagnostic::new(
                        item.span,
                        format!(
                            "failed to resolve import {} from {}",
                            item.path.join("."),
                            importer
                        ),
                    )
                    .with_code("E_IMPORT_RESOLVE")
                    .with_source("syl_session"),
                ),
            }
        }
        bound
    }

    fn normalize_path(&self, path: PathBuf) -> Result<PathBuf, ProjectError> {
        let vfs = self.resolver.import_resolver.vfs();
        if vfs.exists(&path) {
            let real = vfs.canonicalize(&path)?;
            if self.resolver.config().packages.module(&path).is_some()
                && (real != path || vfs.children(&path)?.is_some())
            {
                return Err(ProjectError::DependencyLock {
                    path,
                    message: "source path changed after dependency resolution".into(),
                });
            }
            Ok(real)
        } else {
            Ok(path)
        }
    }

    fn ensure_active(token: &CancellationToken) -> Result<(), ProjectError> {
        if token.is_cancelled() {
            Err(ProjectError::Cancelled)
        } else {
            Ok(())
        }
    }
}

/// Value object for a module identity.
///
/// Module paths are validated and constructed together so callers cannot
/// accidentally use a path without applying the session's naming rules.
#[derive(Clone, Debug, PartialEq, Eq)]
struct ModulePath {
    parts: Vec<String>,
}

impl ModulePath {
    fn for_document<V: crate::vfs::Vfs>(
        resolver: &ProjectResolver<V>,
        document: &SourceDocument,
        source_id: SourceId,
    ) -> (Self, Vec<Diagnostic>) {
        let path = document
            .path()
            .and_then(|path| Self::for_path(resolver, path))
            .unwrap_or_else(|| Self::fallback(document));
        let mut diagnostics: Vec<_> = path
            .parts
            .iter()
            .filter(|part| !Self::is_valid_segment(part))
            .map(|part| {
                Diagnostic::new(
                    Span::new_in(source_id, 0, 0),
                    format!("invalid module path segment `{part}`"),
                )
                .with_code("E_INVALID_MODULE_PATH")
                .with_source("syl_session")
            })
            .collect();
        let scope = resolver.config().packages.scope(document.path());
        if !scope.local_only() && scope.workspace_collision(&path.parts) {
            diagnostics.push(
                Diagnostic::new(
                    Span::new_in(source_id, 0, 0),
                    format!(
                        "workspace module `{}` conflicts with a dependency namespace",
                        path.parts.join(".")
                    ),
                )
                .with_code("E_IMPORT_NAMESPACE")
                .with_source("syl_session"),
            );
        }
        (path, diagnostics)
    }

    fn into_parts(self) -> Vec<String> {
        self.parts
    }

    fn for_path<V: crate::vfs::Vfs>(resolver: &ProjectResolver<V>, path: &Path) -> Option<Self> {
        if let Some(module) = resolver.config().packages.module(path) {
            return Some(Self {
                parts: module.to_vec(),
            });
        }
        for root in resolver.import_resolver.std_roots() {
            if let Some(mut parts) = Self::relative_to_root(resolver, path, root) {
                parts.insert(0, "std".to_string());
                return Some(Self { parts });
            }
        }
        // Keep workspace names stable when roots overlap. A nested search
        // directory can also give a valid spelling to a path containing spaces.
        let config = resolver.import_resolver.config();
        let mut invalid = None;
        for root in config
            .workspace_roots()
            .iter()
            .chain(config.package_roots())
        {
            if let Some(parts) = Self::relative_to_root(resolver, path, root) {
                if parts.iter().all(|part| Self::is_valid_segment(part)) {
                    return Some(Self { parts });
                }
                invalid.get_or_insert(Self { parts });
            }
        }
        if invalid.is_some() {
            return invalid;
        }
        path.file_stem()
            .and_then(|stem| stem.to_str())
            .map(|stem| Self {
                parts: vec![stem.to_string()],
            })
    }

    fn fallback(document: &SourceDocument) -> Self {
        // A numbered scratch buffer has no user-supplied module name. Keep
        // its original source URI while assigning a valid, distinct identity.
        if let Some(number) = document.uri().as_str().strip_prefix("untitled:Untitled-")
            && !number.is_empty()
            && number.bytes().all(|b| b.is_ascii_digit())
        {
            return Self {
                parts: vec![format!("__syl_untitled_{number}")],
            };
        }
        let parts = document
            .uri()
            .as_str()
            .rsplit(['/', ':'])
            .find(|segment| !segment.is_empty())
            .map(|segment| vec![segment.to_string()])
            .unwrap_or_else(|| vec!["scratch".to_string()]);
        Self { parts }
    }

    fn relative_to_root<V: crate::vfs::Vfs>(
        resolver: &ProjectResolver<V>,
        path: &Path,
        root: &Path,
    ) -> Option<Vec<String>> {
        Self::relative_to(path, root).or_else(|| {
            resolver
                .import_resolver
                .vfs()
                .canonicalize(root)
                .ok()
                .and_then(|root| Self::relative_to(path, &root))
        })
    }

    fn relative_to(path: &Path, root: &Path) -> Option<Vec<String>> {
        let relative = path.strip_prefix(root).ok()?;
        let parts = relative
            .components()
            .filter_map(|component| component.as_os_str().to_str())
            .filter(|segment| *segment != ".")
            .map(|segment| segment.strip_suffix(".syl").unwrap_or(segment).to_string())
            .collect::<Vec<_>>();
        (!parts.is_empty()).then_some(parts)
    }

    fn is_valid_segment(segment: &str) -> bool {
        let mut chars = segment.chars();
        let Some(first) = chars.next() else {
            return false;
        };
        (first == '_' || first.is_ascii_alphabetic())
            && chars.all(|ch| ch == '_' || ch.is_ascii_alphanumeric())
    }
}

#[derive(Debug)]
#[non_exhaustive]
struct OverlayImportCatalog {
    paths: BTreeSet<PathBuf>,
}

impl OverlayImportCatalog {
    fn from_documents(overlays: &BTreeMap<DocumentUri, SourceDocument>) -> Self {
        Self {
            paths: overlays
                .values()
                .filter_map(|document| document.path().map(Path::to_path_buf))
                .collect(),
        }
    }

    fn contains(&self, path: &Path) -> bool {
        self.paths.contains(path)
    }
}
