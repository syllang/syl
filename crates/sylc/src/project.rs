//! Resolve project inputs once. Commands that need Syl semantics share the same
//! snapshot, diagnostic order and complete set of files to protect from writes.
mod resources;

use crate::{Report, cli::CommonArgs, cli_error, diagnostics::project_error, instance};
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};
use syl_session::instance::ResourceInputs;
use syl_session::{AnalysisHost, AnalysisSnapshot, FsVfs, ProjectConfig, ProjectManifest, Vfs};
use syl_span::{Diagnostic, SourceId};

#[derive(Clone, Copy)]
pub(crate) enum InputKind {
    Syl,
    Ip,
}

pub(crate) struct ResolvedProject {
    pub(crate) inputs: Vec<PathBuf>,
    pub(crate) manifest: Option<ProjectManifest>,
    config: ProjectConfig,
    instance: Option<instance::Saved>,
    cwd: PathBuf,
    resources: Vec<String>,
}

impl ResolvedProject {
    pub(crate) fn resolve(
        common: &CommonArgs,
        mut inputs: Vec<PathBuf>,
        cwd: &Path,
        kind: InputKind,
    ) -> Result<Self, Box<Diagnostic>> {
        let manifest = resolve_manifest(common, &inputs, cwd, kind)?;
        let config = manifest.as_ref().map_or_else(
            || ProjectConfig::new().with_workspace_root(cwd.into()),
            ProjectManifest::to_project_config,
        );
        let std_roots = merged_roots(&common.std_roots, config.std_roots(), cwd)?;
        let package_roots = merged_roots(&common.package_roots, config.package_roots(), cwd)?;
        let config = config
            .with_search_roots(std_roots, package_roots)
            .with_no_std(common.no_std);
        if inputs.is_empty()
            && let Some(manifest) = &manifest
        {
            inputs.extend_from_slice(manifest.workspace_roots());
        }
        Ok(Self {
            inputs,
            manifest,
            config,
            cwd: cwd.to_path_buf(),
            resources: common.resources.clone(),
            instance: common
                .instance
                .as_deref()
                .map(instance::Saved::load)
                .transpose()?,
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
            .chain(self.metadata_inputs())
            .chain(self.instance.as_ref().map(|saved| saved.path()))
    }

    /// Include inputs even when the module was never imported by a design.
    /// Formatting may edit project Syl files, but must preserve these paths.
    pub(crate) fn metadata_inputs(&self) -> impl Iterator<Item = &Path> {
        self.manifest.iter().flat_map(|manifest| {
            std::iter::once(manifest.manifest_path())
                .chain(
                    manifest
                        .opaque_summary_paths()
                        .iter()
                        // Formatting does not require summaries to exist.
                        .filter(|path| path.try_exists().unwrap_or(true))
                        .map(PathBuf::as_path),
                )
                .chain(manifest.dependency_inputs().iter().map(PathBuf::as_path))
                .chain(
                    manifest
                        .resource_paths()
                        .filter(|path| path.try_exists().unwrap_or(true)),
                )
        })
    }

    pub(crate) fn analysis_host(&self) -> Result<AnalysisHost, Box<Diagnostic>> {
        let mut host = AnalysisHost::with_config(self.config.clone());
        if let Some(manifest) = &self.manifest {
            host.load_manifest_opaque_summaries(manifest)
                .map_err(project_error)?;
        }
        Ok(host)
    }

    pub(crate) fn search_roots(&self) -> impl Iterator<Item = &PathBuf> {
        self.config
            .std_roots()
            .iter()
            .chain(self.config.package_roots())
    }

    /// Run the command only after both loading and semantic analysis succeed.
    /// Keep source locations for errors and warnings from any stage.
    pub(crate) fn with_analysis(
        mut self,
        report: &mut Report,
        command: impl FnOnce(&Analysis, &mut Report) -> Result<(), Box<Diagnostic>>,
    ) -> Result<(), Box<Diagnostic>> {
        let entries = self
            .resources
            .iter()
            .map(|arg| {
                let (declared, path) = arg.split_once('=').ok_or_else(|| {
                    cli_error(
                        "E_CLI",
                        format!("expected --resource DECLARED=PATH, got {arg}"),
                    )
                })?;
                Ok((declared.to_owned(), PathBuf::from(path)))
            })
            .collect::<Result<Vec<_>, Box<Diagnostic>>>()?;
        let resources = ResourceInputs::with_overrides(self.manifest.as_ref(), &self.cwd, entries)
            .map_err(instance::diagnostic)?;
        let inputs = self.require_inputs()?;
        let mut host = self.analysis_host()?;
        let snapshot = host.load(inputs).map_err(project_error)?;
        report.diagnostics.extend_from_slice(snapshot.diagnostics());
        if !report.has_errors() {
            report.diagnostics.extend(snapshot.semantic_diagnostics());
        }
        let verification = if report.has_errors() {
            Ok(())
        } else {
            self.instance
                .as_mut()
                .map_or(Ok(()), |saved| saved.verify(&snapshot, &resources))
        };
        let analysis = Analysis {
            project: &self,
            snapshot,
            resources,
        };
        let result = if report.has_errors() {
            Ok(())
        } else {
            verification.and_then(|()| command(&analysis, report))
        };
        // The normal success path can render an empty report without copying
        // the text of every source file and its line index.
        if result.is_err() || !report.diagnostics.is_empty() {
            report.source_map = analysis.snapshot.source_map().clone();
        }
        result
    }
}

pub(crate) struct Analysis<'a> {
    pub(crate) project: &'a ResolvedProject,
    pub(crate) snapshot: AnalysisSnapshot,
    pub(crate) resources: ResourceInputs<'a>,
}

impl Analysis<'_> {
    /// The project verifies the selected instance before invoking any command.
    pub(crate) fn instance(&self) -> Option<&syl_session::instance::Instance> {
        self.project
            .instance
            .as_ref()
            .map(|saved| saved.description())
    }

    pub(crate) fn dependency_sources(&self) -> BTreeSet<SourceId> {
        let roots = self
            .project
            .manifest
            .as_ref()
            .map_or(&[][..], ProjectManifest::dependency_roots);
        self.snapshot
            .files()
            .iter()
            .filter(|file| {
                file.path()
                    .is_some_and(|path| roots.iter().any(|root| path.starts_with(root)))
            })
            .map(|file| file.source_id())
            .collect()
    }

    pub(crate) fn protected(&self) -> impl Iterator<Item = &Path> {
        self.snapshot
            .files()
            .iter()
            .filter_map(|file| file.path())
            .chain(self.project.protected())
            .chain(
                self.resources
                    .override_paths()
                    .filter(|path| path.try_exists().unwrap_or(true)),
            )
            // Unconfigured images resolve from the working directory and may
            // only be produced after RTL emission.
            .chain(
                self.snapshot
                    .hwir()
                    .into_iter()
                    .flat_map(|design| design.memory_init_files())
                    .filter(|declared| {
                        self.resources.source(declared)
                            == syl_session::instance::ResourceSource::Declaration
                    })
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

fn resolve_manifest(
    common: &CommonArgs,
    inputs: &[PathBuf],
    cwd: &Path,
    kind: InputKind,
) -> Result<Option<ProjectManifest>, Box<Diagnostic>> {
    if let Some(path) = &common.manifest {
        return ProjectManifest::load(path).map(Some).map_err(project_error);
    }
    if inputs.is_empty() {
        return ProjectManifest::discover_and_load(cwd).map_err(project_error);
    }
    let mut manifests = Vec::new();
    let mut ip_inputs = Vec::new();
    for input in inputs {
        let Some(path) = ProjectManifest::discover(input).map_err(project_error)? else {
            continue;
        };
        if matches!(kind, InputKind::Ip) {
            ip_inputs.push((input.as_path(), path.clone()));
        }
        if !manifests.contains(&path) {
            manifests.push(path);
        }
    }
    if !ip_inputs.is_empty()
        && let Some(project) = ip_project(cwd, &ip_inputs, &manifests)?
    {
        return Ok(Some(project));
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

/// A dependency's IP belongs to the consuming project's lock. A package
/// opened directly still uses its own manifest. From outside a project, an
/// enclosing manifest can own a nested package's inputs.
fn ip_project(
    cwd: &Path,
    inputs: &[(&Path, PathBuf)],
    manifests: &[PathBuf],
) -> Result<Option<ProjectManifest>, Box<Diagnostic>> {
    let discover = |path: &Path| ProjectManifest::discover(path).ok().flatten();
    let current = discover(cwd);
    if manifests.len() == 1 && current.as_ref() == manifests.first() {
        return Ok(None);
    }
    // A local wrapper supplied alongside a sibling package also identifies
    // the consumer when the command is launched from outside the project.
    let companions = if manifests.len() > 1 { manifests } else { &[] };
    let enclosing = manifests
        .iter()
        .filter_map(|path| discover(path.parent()?.parent()?));
    let mut checked = BTreeSet::new();
    for candidate in current
        .into_iter()
        .chain(companions.iter().cloned())
        .chain(enclosing)
    {
        if !checked.insert(candidate.clone()) {
            continue;
        }
        let mut claimed = false;
        let mut unrelated = false;
        let project = ProjectManifest::load_tracking_inputs(&candidate, |roots, files| {
            for (input, nearest) in inputs {
                if nearest == &candidate {
                    continue;
                }
                if nearest
                    .parent()
                    .is_some_and(|dir| roots.iter().any(|root| root == dir))
                    && input.canonicalize().is_ok_and(|path| files.contains(&path))
                {
                    claimed = true;
                } else {
                    unrelated = true;
                }
            }
        });
        // Only the declared owner can reject these inputs. An unrelated
        // broken ancestor must not interfere with a standalone project.
        if claimed && !unrelated {
            return project.map(Some).map_err(project_error);
        }
        // Mixed manifests already require an explicit choice if no common
        // owner is found. Do not silently fall back to a single vendor either.
        if claimed && manifests.len() == 1 {
            return Err(cli_error(
                "E_CLI",
                "only some inputs are declared as package IP; pass --manifest explicitly",
            ));
        }
    }
    Ok(None)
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
