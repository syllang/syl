//! Project configuration and external metadata decoding at the VFS boundary.
mod dependencies;
mod opaque;
#[cfg(test)]
mod opaque_tests;
#[cfg(test)]
mod tests;

use crate::{FsVfs, ProjectConfig, ProjectError, Vfs};
pub use dependencies::{DependencyLock, GitDependency, LOCK_FILE_NAME, LockedPackage};
use dependencies::{DependencySet, Operation, RawDependency};
pub(crate) use dependencies::{ImportScope, PackageCatalog};
pub(crate) use dependencies::{digest as sha256, location};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};
use syl_sema::OpaqueSummaryTable;

/// Conventional project manifest filename.
pub const MANIFEST_FILE_NAME: &str = "syl.toml";

/// Parsed and path-resolved `syl.toml` project manifest.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ProjectManifest {
    manifest_path: PathBuf,
    pub(crate) sha256: String,
    root_dir: PathBuf,
    name: Option<String>,
    version: Option<String>,
    edition: Option<String>,
    workspace_roots: Vec<PathBuf>,
    std_roots: Vec<PathBuf>,
    package_roots: Vec<PathBuf>,
    opaque_summary_paths: Vec<PathBuf>,
    pub(crate) resources: BTreeMap<String, ResourceFile>,
    dependencies: DependencySet,
}

impl ProjectManifest {
    /// Conventional project manifest filename.
    pub const FILE_NAME: &str = MANIFEST_FILE_NAME;

    /// Discover the nearest manifest starting at a file or directory.
    pub fn discover(start: &Path) -> Result<Option<PathBuf>, ProjectError> {
        Self::discover_with_vfs(start, &FsVfs)
    }

    /// Discover the nearest manifest using an explicit virtual filesystem.
    pub fn discover_with_vfs<V: Vfs>(
        start: &Path,
        vfs: &V,
    ) -> Result<Option<PathBuf>, ProjectError> {
        let mut anchor = absolute(start);
        if vfs.exists(&anchor) {
            anchor = vfs.canonicalize(&anchor)?;
        }
        if anchor.file_name() == Some(MANIFEST_FILE_NAME.as_ref()) && vfs.exists(&anchor) {
            return Ok(Some(anchor));
        }
        for dir in anchor.ancestors() {
            let candidate = dir.join(MANIFEST_FILE_NAME);
            if vfs.exists(&candidate) {
                return vfs.canonicalize(&candidate).map(Some);
            }
        }
        Ok(None)
    }

    /// Load and validate a manifest and any dependency lock entirely offline.
    pub fn load(path: &Path) -> Result<Self, ProjectError> {
        Self::load_with_vfs(path, &FsVfs)
    }

    /// Load, validate, and resolve paths using an explicit virtual filesystem.
    pub fn load_with_vfs<V: Vfs>(path: &Path, vfs: &V) -> Result<Self, ProjectError> {
        Self::load_observing_inputs(path, vfs, |_, _| {})
    }

    /// Load offline, reporting resolved package directories and declared IP files
    /// to a file watcher before lock verification. The callback only runs after
    /// path resolution succeeds. Only a verified manifest is returned to the caller.
    pub fn load_tracking_inputs(
        path: &Path,
        track: impl FnOnce(&[PathBuf], &[PathBuf]),
    ) -> Result<Self, ProjectError> {
        Self::load_observing_inputs(path, &FsVfs, track)
    }

    fn load_observing_inputs<V: Vfs>(
        path: &Path,
        vfs: &V,
        track: impl FnOnce(&[PathBuf], &[PathBuf]),
    ) -> Result<Self, ProjectError> {
        let manifest = Self::resolve(path, vfs, Operation::Verify)?;
        track(manifest.dependency_roots(), manifest.ip_files());
        manifest.dependencies.verify(vfs)?;
        Ok(manifest)
    }

    /// Resolve the local dependency graph and atomically write `syl.lock`.
    /// This is an explicit operation. Ordinary project loading never writes it.
    pub fn update_lockfile(path: &Path) -> Result<Self, ProjectError> {
        Self::resolve(path, &FsVfs, Operation::Update(None))
    }

    /// Explicitly update the lock using a caller-supplied transport for new or
    /// missing Git revisions. The transport must verify the commit and install
    /// its files at the given destination without overwriting user data.
    pub fn update_lockfile_with(
        path: &Path,
        fetch: impl Fn(&GitDependency) -> Result<(), ProjectError>,
    ) -> Result<Self, ProjectError> {
        Self::resolve(path, &FsVfs, Operation::Update(Some(&fetch)))
    }

    /// Populate missing Git sources pinned by the existing lock. A different
    /// URL or revision never reaches the supplied transport.
    pub fn fetch_dependencies(
        path: &Path,
        fetch: impl Fn(&GitDependency) -> Result<(), ProjectError>,
    ) -> Result<Self, ProjectError> {
        let manifest = Self::resolve(path, &FsVfs, Operation::Fetch(&fetch))?;
        manifest.dependencies.verify(&FsVfs)?;
        Ok(manifest)
    }

    fn resolve<V: Vfs>(
        path: &Path,
        vfs: &V,
        operation: Operation<'_>,
    ) -> Result<Self, ProjectError> {
        let mut path = absolute(path);
        if vfs.exists(&path) {
            path = vfs.canonicalize(&path)?;
        }
        let invalid = |message: String| ProjectError::ManifestInvalid {
            path: path.clone(),
            message,
        };
        let root = path
            .parent()
            .ok_or_else(|| invalid("manifest has no parent directory".into()))?;
        let text = vfs.read_to_string(&path)?;
        let raw = RawManifest::parse(&path, &text)?;
        let (dependencies, initial_lock) = DependencySet::resolve(&path, &raw, vfs, operation)?;
        let resolve = |paths: Vec<String>| -> Result<Vec<PathBuf>, ProjectError> {
            let mut resolved = Vec::new();
            for raw in paths {
                if raw.trim().is_empty() {
                    return Err(invalid("configured paths must not be blank".into()));
                }
                let joined = root.join(raw);
                let path = if vfs.exists(&joined) {
                    vfs.canonicalize(&joined)?
                } else {
                    normalize_lexical(&joined)
                };
                if !resolved.contains(&path) {
                    resolved.push(path);
                }
            }
            Ok(resolved)
        };
        let manifest = Self {
            manifest_path: path.clone(),
            sha256: sha256(&text),
            root_dir: root.to_path_buf(),
            name: raw.project.name,
            version: raw.project.version,
            edition: raw.project.edition,
            workspace_roots: resolve(
                raw.paths
                    .workspace_roots
                    .unwrap_or_else(|| vec![".".into()]),
            )?,
            std_roots: resolve(raw.paths.std_roots)?,
            package_roots: resolve(raw.paths.package_roots)?,
            opaque_summary_paths: resolve(raw.paths.opaque_summaries)?,
            resources: raw
                .resources
                .into_iter()
                .map(|(declared, mut resource)| {
                    resource.path = root.join(resource.path);
                    (declared, resource)
                })
                .collect(),
            dependencies,
        };
        if matches!(operation, Operation::Update(_)) {
            if vfs.read_to_string(&path)? != text {
                return Err(ProjectError::DependencyLock {
                    path: root.join(LOCK_FILE_NAME),
                    message: "project manifest changed during update".into(),
                });
            }
            manifest.dependencies.write(initial_lock.as_ref())?;
        }
        Ok(manifest)
    }

    /// Discover and load the nearest manifest, if any.
    pub fn discover_and_load(start: &Path) -> Result<Option<Self>, ProjectError> {
        Self::discover_and_load_with_vfs(start, &FsVfs)
    }

    /// Discover and load using an explicit virtual filesystem.
    pub fn discover_and_load_with_vfs<V: Vfs>(
        start: &Path,
        vfs: &V,
    ) -> Result<Option<Self>, ProjectError> {
        Self::discover_with_vfs(start, vfs)?
            .map(|path| Self::load_with_vfs(&path, vfs))
            .transpose()
    }

    pub fn manifest_path(&self) -> &Path {
        &self.manifest_path
    }
    pub fn root_dir(&self) -> &Path {
        &self.root_dir
    }

    pub(crate) fn relative_path(&self, path: &Path) -> Result<String, ProjectError> {
        dependencies::location(&self.root_dir, path)
    }
    pub fn name(&self) -> Option<&str> {
        self.name.as_deref()
    }
    pub fn version(&self) -> Option<&str> {
        self.version.as_deref()
    }
    pub fn edition(&self) -> Option<&str> {
        self.edition.as_deref()
    }
    pub fn workspace_roots(&self) -> &[PathBuf] {
        &self.workspace_roots
    }
    pub fn std_roots(&self) -> &[PathBuf] {
        &self.std_roots
    }
    pub fn package_roots(&self) -> &[PathBuf] {
        &self.package_roots
    }
    pub fn opaque_summary_paths(&self) -> &[PathBuf] {
        &self.opaque_summary_paths
    }

    /// All project image paths, including those configured for other tops.
    /// These paths are resolved without requiring the files to exist.
    pub fn resource_paths(&self) -> impl Iterator<Item = &Path> {
        self.resources.values().map(|r| r.path.as_path())
    }

    /// Portable, deterministically ordered package metadata and SHA-256 pins.
    pub fn dependency_lock(&self) -> &DependencyLock {
        &self.dependencies.lock
    }

    /// Absolute paths to all locked manifests, sources, IP and the lockfile.
    pub fn dependency_inputs(&self) -> &[PathBuf] {
        &self.dependencies.inputs
    }

    /// Package directories to exclude from recursive workspace operations.
    pub fn dependency_roots(&self) -> &[PathBuf] {
        self.dependencies.catalog.roots()
    }

    /// Absolute paths of declared third-party IP. These are passive inputs.
    pub fn ip_files(&self) -> &[PathBuf] {
        &self.dependencies.ip_files
    }

    /// Build a configuration containing the resolved search roots.
    pub fn to_project_config(&self) -> ProjectConfig {
        ProjectConfig::builder()
            .workspace_roots(self.workspace_roots.clone())
            .std_roots(self.std_roots.clone())
            .package_roots(self.package_roots.clone())
            .build()
            .with_packages(self.dependencies.catalog.clone())
    }

    /// Parse and merge all declared summary files in declaration order.
    pub fn load_opaque_summaries(&self) -> Result<OpaqueSummaryTable, ProjectError> {
        self.load_opaque_summaries_with_vfs(&FsVfs)
    }

    /// Parse and merge all declared summary files using an explicit VFS.
    pub fn load_opaque_summaries_with_vfs<V: Vfs>(
        &self,
        vfs: &V,
    ) -> Result<OpaqueSummaryTable, ProjectError> {
        self.visit_opaque_summaries(vfs, |_, _| Ok(()))
    }

    /// Observe the exact bytes used to decode each trusted metadata file.
    pub(crate) fn visit_opaque_summaries(
        &self,
        vfs: &impl Vfs,
        mut visit: impl FnMut(&Path, &str) -> Result<(), ProjectError>,
    ) -> Result<OpaqueSummaryTable, ProjectError> {
        let mut table = OpaqueSummaryTable::new();
        for path in &self.opaque_summary_paths {
            let (summaries, text) = opaque::load(path, vfs)?;
            visit(path, &text)?;
            table.merge_from(&summaries);
        }
        Ok(table)
    }
}

fn absolute(path: &Path) -> PathBuf {
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir().map_or_else(|_| path.to_path_buf(), |cwd| cwd.join(path))
    }
}

fn normalize_lexical(path: &Path) -> PathBuf {
    let mut result = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if matches!(result.components().next_back(), Some(Component::Normal(_))) {
                    result.pop();
                } else if !result.has_root() {
                    result.push(component);
                }
            }
            _ => result.push(component),
        }
    }
    result
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct RawManifest {
    schema_version: Option<u32>,
    project: RawProject,
    paths: RawPaths,
    dependencies: BTreeMap<String, RawDependency>,
    resources: BTreeMap<String, ResourceFile>,
    ip: RawIp,
}

impl RawManifest {
    fn parse(path: &Path, text: &str) -> Result<Self, ProjectError> {
        let mut raw: Self = toml::from_str(text).map_err(|err| ProjectError::ManifestParse {
            path: path.into(),
            message: err.to_string(),
        })?;
        let invalid = |message: &str| ProjectError::ManifestInvalid {
            path: path.into(),
            message: message.into(),
        };
        if raw.schema_version.is_some_and(|v| v != 1) {
            return Err(invalid("unsupported schema_version, expected 1"));
        }
        if raw.schema_version.is_none() && !raw.resources.is_empty() {
            return Err(invalid(
                "set schema_version = 1 to declare memory resources",
            ));
        }
        if raw.schema_version.is_none()
            && (!raw.dependencies.is_empty()
                || !raw.ip.files.is_empty()
                || raw.project.exports.is_some())
        {
            return Err(invalid(
                "set schema_version = 1 to declare dependencies, exports or IP",
            ));
        }
        if raw
            .project
            .name
            .as_ref()
            .is_some_and(|name| name.trim().is_empty())
        {
            return Err(invalid("project.name must not be blank"));
        }
        for (name, resource) in &mut raw.resources {
            resource.validate(path, name).map_err(|e| invalid(&e))?;
        }
        Ok(raw)
    }
}

/// Keep image reads out of workspace discovery and dependency resolution.
/// Only a consumer of the selected hardware may require the bytes.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ResourceFile {
    pub path: PathBuf,
    pub sha256: Option<String>,
}

impl ResourceFile {
    fn validate(&mut self, manifest: &Path, name: &str) -> Result<(), String> {
        for raw in [name, self.path.to_str().unwrap_or_default()] {
            if dependencies::portable_path(manifest, raw).is_err() {
                return Err(format!(
                    "resources.{name:?} requires portable relative paths, got {raw:?}"
                ));
            }
        }
        if let Some(pin) = &mut self.sha256 {
            if pin.len() != 64 || !pin.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err(format!(
                    "resources.{name:?}.sha256 must be 64 hexadecimal digits"
                ));
            }
            pin.make_ascii_lowercase();
        }
        Ok(())
    }
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct RawProject {
    name: Option<String>,
    version: Option<String>,
    edition: Option<String>,
    exports: Option<Vec<String>>,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct RawIp {
    files: Vec<String>,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct RawPaths {
    workspace_roots: Option<Vec<String>>,
    std_roots: Vec<String>,
    package_roots: Vec<String>,
    opaque_summaries: Vec<String>,
}
