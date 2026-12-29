//! The root manifest owns the one dependency lock. Dependency manifests
//! contribute only source packages, direct edges and explicitly listed IP.
mod files;
mod graph;
mod imports;
mod lock;
mod source;

use super::RawManifest;
use crate::{MANIFEST_FILE_NAME, ProjectError, Vfs};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::Arc,
};

pub(crate) use files::location;
pub(super) use files::portable_path;
pub(super) use graph::RawDependency;
pub(crate) use imports::{ImportScope, PackageCatalog};
pub(crate) use lock::digest;
pub use lock::{DependencyLock, LOCK_FILE_NAME, LockedPackage};
pub use source::GitDependency;
pub(super) use source::Operation;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct DependencySet {
    pub(super) lock: DependencyLock,
    pub(super) inputs: Vec<PathBuf>,
    pub(super) ip_files: Vec<PathBuf>,
    pub(super) catalog: Arc<PackageCatalog>,
    path: PathBuf,
    managed: bool,
}

fn bad(path: &Path, message: impl Into<String>) -> ProjectError {
    ProjectError::Dependency {
        path: path.into(),
        message: message.into(),
    }
}

impl DependencySet {
    pub(super) fn resolve<V: Vfs>(
        manifest: &Path,
        raw: &RawManifest,
        vfs: &V,
        operation: Operation<'_>,
    ) -> Result<(Self, Option<lock::LockSnapshot>), ProjectError> {
        let root = manifest.parent().expect("checked manifest parent");
        let path = root.join(LOCK_FILE_NAME);
        let managed = !raw.dependencies.is_empty()
            || !raw.ip.files.is_empty()
            || (raw.schema_version.is_some() && vfs.exists(&path));
        if managed && path == manifest {
            return Err(bad(
                manifest,
                "the lockfile would overwrite the project manifest",
            ));
        }

        let previous = if managed && !matches!(operation, Operation::Verify) {
            lock::existing(&path, vfs, matches!(operation, Operation::Update(_)))?
        } else {
            None
        };
        let sources = source::Sources {
            project: root,
            operation,
            previous: previous.as_ref().map(|snapshot| &snapshot.graph),
        };
        let packages = graph::resolve(manifest, raw, vfs, sources)?;
        let roots = packages
            .values()
            .map(|p| p.root.clone())
            .collect::<BTreeSet<_>>();
        let mut catalog = PackageCatalog::default();
        let mut inputs = Vec::new();
        let mut ip_files = Vec::new();
        let mut lock = DependencyLock {
            schema_version: 1,
            dependencies: graph::aliases(raw),
            ip_files: files::ip(vfs, root, &raw.ip.files, &mut ip_files)?,
            packages: Vec::new(),
        };

        for (name, package) in packages {
            let manifest = package.root.join(MANIFEST_FILE_NAME);
            inputs.push(manifest.clone());
            let mut pins = BTreeMap::from([(MANIFEST_FILE_NAME.into(), package.checksum.clone())]);
            let mut modules = BTreeSet::new();
            for source in files::sources(vfs, &package, &roots)? {
                modules.insert(source.module.join("."));
                inputs.push(source.path.clone());
                pins.insert(source.relative.clone(), source.checksum.clone());
                catalog.add(&name, source)?;
            }
            let ip = files::ip(vfs, &package.root, &package.raw.ip.files, &mut ip_files)?;
            if modules.is_empty() && ip.is_empty() {
                return Err(bad(
                    &manifest,
                    "package contains no Syl sources or IP files",
                ));
            }
            let exports = if let Some(exports) = &package.raw.project.exports {
                let mut unique = BTreeSet::new();
                for module in exports {
                    if !modules.contains(module) || !unique.insert(module.clone()) {
                        return Err(bad(
                            &manifest,
                            format!("unknown or duplicate export `{module}`"),
                        ));
                    }
                }
                unique
            } else {
                modules
            };
            lock.packages.push(LockedPackage {
                name,
                version: package.version,
                path: files::location(root, &package.root)?,
                git: package.origin.as_ref().map(|pin| pin.git.clone()),
                rev: package.origin.as_ref().map(|pin| pin.rev.clone()),
                exports: exports.into_iter().collect(),
                dependencies: graph::aliases(&package.raw),
                files: pins,
                ip_files: ip,
            });
        }
        catalog.configure(roots, &lock);
        ip_files.sort();
        ip_files.dedup();
        inputs.extend(ip_files.iter().cloned());
        if managed {
            inputs.push(path.clone());
        }
        inputs.sort();
        inputs.dedup();
        let dependencies = Self {
            lock,
            inputs,
            ip_files,
            catalog: Arc::new(catalog),
            path,
            managed,
        };
        Ok((dependencies, previous))
    }
}

#[cfg(test)]
mod source_tests;
#[cfg(test)]
mod tests;
