//! Resolve project inputs once. Commands that need Syl semantics share the same
//! snapshot, diagnostic order and complete set of files to protect from writes.

use crate::{Report, cli::CommonArgs, cli_error, diagnostics::project_error};
use std::path::{Path, PathBuf};
use syl_session::{AnalysisHost, AnalysisSnapshot, FsVfs, ProjectConfig, ProjectManifest, Vfs};
use syl_span::Diagnostic;

pub(crate) struct ResolvedProject {
    pub(crate) inputs: Vec<PathBuf>,
    pub(crate) manifest: Option<ProjectManifest>,
    config: ProjectConfig,
}

impl ResolvedProject {
    pub(crate) fn resolve(
        common: &CommonArgs,
        mut inputs: Vec<PathBuf>,
        cwd: &Path,
    ) -> Result<Self, Box<Diagnostic>> {
        let manifest = resolve_manifest(common, &inputs, cwd)?;
        let config = manifest.as_ref().map_or_else(
            || ProjectConfig::new().with_workspace_root(cwd.into()),
            ProjectManifest::to_project_config,
        );
        let std_roots = merged_roots(&common.std_roots, config.std_roots(), cwd)?;
        let package_roots = merged_roots(&common.package_roots, config.package_roots(), cwd)?;
        let config = ProjectConfig::builder()
            .workspace_roots(config.workspace_roots().to_vec())
            .std_roots(std_roots)
            .no_std(common.no_std)
            .package_roots(package_roots)
            .build();
        if inputs.is_empty()
            && let Some(manifest) = &manifest
        {
            inputs.extend_from_slice(manifest.workspace_roots());
        }
        Ok(Self {
            inputs,
            manifest,
            config,
        })
    }

    pub(crate) fn require_inputs(&self) -> Result<&[PathBuf], Box<Diagnostic>> {
        if self.inputs.is_empty() {
            return Err(cli_error(
                "E_CLI",
                "no input files specified and no workspace roots available; pass FILE_OR_DIR or configure syl.toml",
            ));
        }
        Ok(&self.inputs)
    }

    pub(crate) fn protected(&self) -> impl Iterator<Item = &Path> {
        self.inputs
            .iter()
            .map(PathBuf::as_path)
            .chain(self.manifest.iter().map(ProjectManifest::manifest_path))
            .chain(
                self.manifest
                    .iter()
                    .flat_map(|manifest| manifest.opaque_summary_paths())
                    .map(PathBuf::as_path),
            )
    }

    /// Run the command only after both loading and semantic analysis succeed.
    /// Keep source locations for errors and warnings from any stage.
    pub(crate) fn with_analysis(
        self,
        report: &mut Report,
        command: impl FnOnce(&Analysis, &mut Vec<Diagnostic>) -> Result<(), Box<Diagnostic>>,
    ) -> Result<(), Box<Diagnostic>> {
        let inputs = self.require_inputs()?;
        let mut host = AnalysisHost::with_config(self.config.clone());
        if let Some(manifest) = &self.manifest {
            host.load_manifest_opaque_summaries(manifest)
                .map_err(project_error)?;
        }
        let snapshot = host.load(inputs).map_err(project_error)?;
        report.diagnostics.extend_from_slice(snapshot.diagnostics());
        if !report.has_errors() {
            report.diagnostics.extend(snapshot.semantic_diagnostics());
        }
        let analysis = Analysis {
            project: self,
            snapshot,
        };
        let result = if report.has_errors() {
            Ok(())
        } else {
            command(&analysis, &mut report.diagnostics)
        };
        // The normal success path can render an empty report without copying
        // the text of every source file and its line index.
        if result.is_err() || !report.diagnostics.is_empty() {
            report.source_map = analysis.snapshot.source_map().clone();
        }
        result
    }
}

pub(crate) struct Analysis {
    pub(crate) project: ResolvedProject,
    pub(crate) snapshot: AnalysisSnapshot,
}

impl Analysis {
    pub(crate) fn protected(&self) -> impl Iterator<Item = &Path> {
        self.snapshot
            .files()
            .iter()
            .filter_map(|file| file.path())
            .chain(self.project.protected())
            // Images resolve from the command's working directory. They may
            // be produced after RTL emission, so skip only known-missing files.
            .chain(
                self.snapshot
                    .hwir()
                    .into_iter()
                    .flat_map(|design| design.memory_init_files())
                    .map(Path::new)
                    .filter(|path| path.try_exists().unwrap_or(true)),
            )
    }
}

pub(crate) fn missing_graph() -> Box<Diagnostic> {
    cli_error(
        "E_EMIT",
        "clean analysis snapshot did not produce a hardware graph",
    )
}

pub(crate) fn resolve_manifest(
    common: &CommonArgs,
    inputs: &[PathBuf],
    cwd: &Path,
) -> Result<Option<ProjectManifest>, Box<Diagnostic>> {
    if let Some(path) = &common.manifest {
        return ProjectManifest::load(path).map(Some).map_err(project_error);
    }
    if inputs.is_empty() {
        return ProjectManifest::discover_and_load(cwd).map_err(project_error);
    }
    let mut manifests = Vec::new();
    for input in inputs {
        if let Some(path) = ProjectManifest::discover(input).map_err(project_error)?
            && !manifests.contains(&path)
        {
            manifests.push(path);
        }
    }
    if manifests.len() > 1 {
        return Err(cli_error(
            "E_CLI",
            format!(
                "inputs span multiple syl.toml manifests ({}); pass --manifest explicitly",
                manifests
                    .iter()
                    .map(|p| p.display().to_string())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        ));
    }
    manifests
        .first()
        .map(|path| ProjectManifest::load(path))
        .transpose()
        .map_err(project_error)
}

fn merged_roots(
    cli: &[PathBuf],
    manifest: &[PathBuf],
    cwd: &Path,
) -> Result<Vec<PathBuf>, Box<Diagnostic>> {
    let mut roots = Vec::new();
    let vfs = FsVfs::default();
    for root in cli.iter().chain(manifest) {
        let path = cwd.join(root);
        let path = if vfs.exists(&path) {
            vfs.canonicalize(&path).map_err(project_error)?
        } else {
            path
        };
        if !roots.contains(&path) {
            roots.push(path);
        }
    }
    Ok(roots)
}
