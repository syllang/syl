use crate::{
    config::ProjectConfig,
    manifest::ImportScope,
    vfs::{FsVfs, Vfs},
};
use std::path::{Path, PathBuf};

#[derive(Debug)]
#[non_exhaustive]
pub struct ImportResolver<V: Vfs = FsVfs> {
    config: ProjectConfig,
    default_std: crate::stdlib::StdRoot,
    vfs: V,
}

impl ImportResolver<FsVfs> {
    pub fn new(config: ProjectConfig) -> Self {
        Self::with_vfs(config, FsVfs)
    }
}

impl<V: Vfs> ImportResolver<V> {
    pub fn with_vfs(config: ProjectConfig, vfs: V) -> Self {
        let mut default_std = crate::stdlib::StdRoot::default();
        default_std.refresh(&config);
        Self {
            config,
            vfs,
            default_std,
        }
    }

    pub(crate) fn reconfigure(&mut self, config: ProjectConfig) {
        self.default_std.refresh(&config);
        self.config = config;
    }

    pub fn config(&self) -> &ProjectConfig {
        &self.config
    }

    pub fn vfs(&self) -> &V {
        &self.vfs
    }

    pub(crate) fn std_roots(&self) -> impl Iterator<Item = &Path> {
        self.config
            .std_roots()
            .iter()
            .map(PathBuf::as_path)
            .chain(self.default_std.path())
    }

    pub(crate) fn embedded_source(
        &self,
        document: &crate::SourceDocument,
    ) -> Option<&'static crate::stdlib::EmbeddedSource> {
        self.default_std.embedded_source(document)
    }

    /// Resolve an import from the root project using the configured aliases.
    pub fn resolve_use<F>(&self, parts: &[String], overlay_exists: F) -> Option<PathBuf>
    where
        F: FnMut(&Path) -> bool,
    {
        self.resolve_in(self.config.packages.scope(None), parts, overlay_exists)
            .ok()
            .flatten()
    }

    pub(crate) fn resolve_in<F>(
        &self,
        scope: &ImportScope,
        parts: &[String],
        mut overlay_exists: F,
    ) -> Result<Option<PathBuf>, &'static str>
    where
        F: FnMut(&Path) -> bool,
    {
        let path = scope.canonical(parts)?;
        let Some((_, source_module)) = path.split_last() else {
            return Ok(None);
        };
        if let Some(path) = self.config.packages.source(source_module) {
            return Ok(Some(path.to_owned()));
        }
        if !scope.local_only() {
            for base in self.config.workspace_roots() {
                if let Some(path) = self.resolve_candidate(base, source_module, &mut overlay_exists)
                {
                    return Ok(Some(path));
                }
            }
        }
        for base in self.std_roots() {
            let Some(candidate_parts) = source_module.strip_prefix(&["std".to_string()]) else {
                continue;
            };
            if let Some(path) = self.resolve_candidate(base, candidate_parts, &mut overlay_exists) {
                return Ok(Some(path));
            }
        }
        if !scope.local_only() {
            for base in self.config.package_roots() {
                if let Some(path) = self.resolve_candidate(base, source_module, &mut overlay_exists)
                {
                    return Ok(Some(path));
                }
            }
        }
        Ok(None)
    }

    fn use_candidate(&self, parts: &[String]) -> Option<PathBuf> {
        (!parts.is_empty()).then(|| PathBuf::from(format!("{}.syl", parts.join("/"))))
    }

    fn resolve_candidate<F>(
        &self,
        base: &Path,
        parts: &[String],
        overlay_exists: &mut F,
    ) -> Option<PathBuf>
    where
        F: FnMut(&Path) -> bool,
    {
        let path = base.join(self.use_candidate(parts)?);
        let available = self.vfs.exists(&path) || overlay_exists(&path);
        if !available {
            return None;
        }
        // A legacy search root cannot grant access to locked package files.
        let packages = &self.config.packages;
        if !packages.roots().is_empty()
            && packages.contains(self.vfs.canonicalize(&path).as_deref().unwrap_or(&path))
        {
            return None;
        }
        Some(path)
    }
}
