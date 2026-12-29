use crate::manifest::PackageCatalog;
use derive_builder::Builder;
use std::{path::PathBuf, sync::Arc};

/// Configuration for a Syl project — sets workspace, standard library,
/// and package search roots.
#[derive(Clone, Debug, Default, Builder)]
#[builder(pattern = "owned", build_fn(name = "try_build"))]
#[non_exhaustive]
pub struct ProjectConfig {
    #[builder(default)]
    workspace_roots: Vec<PathBuf>,
    #[builder(default)]
    std_roots: Vec<PathBuf>,
    #[builder(default)]
    no_std: bool,
    #[builder(default)]
    package_roots: Vec<PathBuf>,
    #[builder(default, setter(skip))]
    pub(crate) packages: Arc<PackageCatalog>,
}

impl ProjectConfig {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn builder() -> ProjectConfigBuilder {
        ProjectConfigBuilder::default()
    }

    pub fn workspace_roots(&self) -> &[PathBuf] {
        &self.workspace_roots
    }

    pub fn std_roots(&self) -> &[PathBuf] {
        &self.std_roots
    }

    pub(crate) fn no_std(&self) -> bool {
        self.no_std
    }

    pub fn package_roots(&self) -> &[PathBuf] {
        &self.package_roots
    }

    /// Replace legacy search paths while preserving the locked package graph.
    pub fn with_search_roots(
        mut self,
        std_roots: Vec<PathBuf>,
        package_roots: Vec<PathBuf>,
    ) -> Self {
        self.std_roots = std_roots;
        self.package_roots = package_roots;
        self
    }

    pub(crate) fn with_packages(mut self, packages: Arc<PackageCatalog>) -> Self {
        self.packages = packages;
        self
    }

    pub fn with_workspace_root(mut self, root: PathBuf) -> Self {
        self.workspace_roots.push(root);
        self
    }

    /// Disable automatic standard library discovery. Explicit roots still apply.
    pub fn with_no_std(mut self, no_std: bool) -> Self {
        self.no_std = no_std;
        self
    }

    pub fn with_std_root(mut self, root: PathBuf) -> Self {
        self.std_roots.push(root);
        self
    }

    pub fn with_package_root(mut self, root: PathBuf) -> Self {
        self.package_roots.push(root);
        self
    }
}

impl ProjectConfigBuilder {
    pub fn push_workspace_root(mut self, root: PathBuf) -> Self {
        self.workspace_roots.get_or_insert_with(Vec::new).push(root);
        self
    }

    pub fn push_std_root(mut self, root: PathBuf) -> Self {
        self.std_roots.get_or_insert_with(Vec::new).push(root);
        self
    }

    pub fn push_package_root(mut self, root: PathBuf) -> Self {
        self.package_roots.get_or_insert_with(Vec::new).push(root);
        self
    }

    pub fn build(self) -> ProjectConfig {
        self.try_build().expect(
            "ProjectConfigBuilder only fails when required roots are missing, which cannot happen",
        )
    }
}
