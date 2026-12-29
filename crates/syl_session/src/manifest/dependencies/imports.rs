//! Map source-level aliases to stable module identities. Every file in a
//! package sees only its own modules, std and direct dependencies' exports.
use super::{DependencyLock, bad, files::Source, lock::digest};
use crate::ProjectError;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::Arc,
};

#[derive(Debug, PartialEq, Eq)]
struct ModuleSource {
    path: PathBuf,
    text: String,
}

type Modules = BTreeMap<Vec<String>, Arc<ModuleSource>>;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct PackageCatalog {
    roots: Vec<PathBuf>,
    modules: Modules,
    sources: BTreeMap<PathBuf, (Vec<String>, String)>,
    workspace: ImportScope,
    scopes: BTreeMap<String, ImportScope>,
}

impl PackageCatalog {
    pub(super) fn add(&mut self, name: &str, source: Source) -> Result<(), ProjectError> {
        let mut module = source.module;
        module.insert(0, name.into());
        let contents = Arc::new(ModuleSource {
            path: source.path.clone(),
            text: source.text,
        });
        if let Some(other) = self.modules.insert(module.clone(), contents) {
            return Err(bad(
                &source.path,
                format!(
                    "duplicate module `{}`, also supplied by {}",
                    module.join("."),
                    other.path.display()
                ),
            ));
        }
        if self
            .sources
            .insert(source.path.clone(), (module, source.checksum))
            .is_some()
        {
            return Err(bad(
                &source.path,
                "source belongs to multiple package roots",
            ));
        }
        Ok(())
    }

    pub(super) fn configure(&mut self, roots: BTreeSet<PathBuf>, lock: &DependencyLock) {
        self.roots = roots.into_iter().collect();
        if lock.packages.is_empty() {
            return;
        }
        let names = Arc::new(lock.packages.iter().map(|p| p.name.clone()).collect());
        self.workspace = ImportScope::new(None, &lock.dependencies, &names, lock, &self.modules);
        for package in &lock.packages {
            self.scopes.insert(
                package.name.clone(),
                ImportScope::new(
                    Some(&package.name),
                    &package.dependencies,
                    &names,
                    lock,
                    &self.modules,
                ),
            );
        }
    }

    pub(crate) fn roots(&self) -> &[PathBuf] {
        &self.roots
    }

    pub(crate) fn contains(&self, path: &Path) -> bool {
        self.roots.iter().any(|root| path.starts_with(root))
    }

    pub(crate) fn module(&self, path: &Path) -> Option<&[String]> {
        self.sources.get(path).map(|(module, _)| module.as_slice())
    }

    pub(crate) fn verify_source(&self, path: &Path, text: &str) -> Result<(), ProjectError> {
        if let Some((_, pin)) = self.sources.get(path) {
            if &digest(text) != pin {
                return Err(ProjectError::DependencyLock {
                    path: path.into(),
                    message: "source changed after dependency resolution, reload the manifest"
                        .into(),
                });
            }
        } else if self.contains(path) {
            return Err(bad(path, "file is outside the locked source set"));
        }
        Ok(())
    }

    pub(crate) fn source(&self, module: &[String]) -> Option<&Path> {
        self.modules.get(module).map(|source| source.path.as_path())
    }

    pub(crate) fn scope(&self, path: Option<&Path>) -> &ImportScope {
        path.and_then(|p| self.module(p))
            .and_then(|module| self.scopes.get(&module[0]))
            .unwrap_or(&self.workspace)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct ImportScope {
    package: Option<Arc<ScopeData>>,
    // A legacy package root inside the workspace can expose a shorter spelling
    // for the same module. Record only imports actually selected by the resolver.
    legacy: BTreeMap<Vec<String>, Vec<String>>,
}

#[derive(Debug, PartialEq, Eq)]
struct ScopeData {
    owner: Option<String>,
    aliases: BTreeMap<String, String>,
    names: Arc<BTreeSet<String>>,
    exported: Modules,
    visible: Vec<Vec<String>>,
}

impl ImportScope {
    fn new(
        owner: Option<&str>,
        aliases: &BTreeMap<String, String>,
        names: &Arc<BTreeSet<String>>,
        lock: &DependencyLock,
        modules: &Modules,
    ) -> Self {
        let mut exported = Modules::new();
        for (alias, name) in aliases {
            if let Some(pkg) = lock.packages.iter().find(|p| &p.name == name) {
                for module in &pkg.exports {
                    let mut path = vec![name.clone()];
                    path.extend(module.split('.').map(String::from));
                    let source = modules.get(&path).expect("validated module export");
                    path[0] = alias.clone();
                    exported.insert(path, Arc::clone(source));
                }
            }
        }
        Self {
            package: Some(Arc::new(ScopeData {
                owner: owner.map(String::from),
                aliases: aliases.clone(),
                names: Arc::clone(names),
                visible: exported.keys().cloned().collect(),
                exported,
            })),
            legacy: BTreeMap::new(),
        }
    }

    pub(crate) fn active(&self) -> bool {
        self.package.is_some() || !self.legacy.is_empty()
    }

    pub(crate) fn bind_legacy(&mut self, parts: &[String], module: Vec<String>) {
        if let Some((_, prefix)) = parts.split_last()
            && prefix != module
        {
            self.legacy.insert(prefix.to_vec(), module);
        }
    }

    pub(crate) fn visible_modules(&self) -> &[Vec<String>] {
        self.package.as_ref().map_or(&[], |scope| &scope.visible)
    }

    pub(crate) fn dependency_source(&self, path: &[String]) -> Option<(&Path, &str)> {
        let source = self.package.as_ref()?.exported.get(path)?;
        Some((&source.path, &source.text))
    }

    pub(crate) fn workspace_collision(&self, module: &[String]) -> bool {
        self.package.as_ref().is_some_and(|scope| {
            module.len() > 1
                && (scope.names.contains(&module[0]) || scope.aliases.contains_key(&module[0]))
        })
    }

    pub(crate) fn canonical(&self, parts: &[String]) -> Result<Vec<String>, &'static str> {
        if let Some((symbol, prefix)) = parts.split_last()
            && let Some(module) = self.legacy.get(prefix)
        {
            let mut resolved = module.clone();
            resolved.push(symbol.clone());
            return Ok(resolved);
        }
        let Some(scope) = &self.package else {
            return Ok(parts.to_vec());
        };
        let Some(first) = parts.first() else {
            return Err("empty import");
        };
        if first == "std" {
            return Ok(parts.to_vec());
        }
        let mut resolved = parts.to_vec();
        if parts.len() >= 3
            && let Some(package) = scope.aliases.get(first)
        {
            if !scope.exported.contains_key(&parts[..parts.len() - 1]) {
                return Err("module is not exported by this dependency");
            }
            resolved[0] = package.clone();
        } else if let Some(owner) = &scope.owner {
            if parts.len() < 3 || first != owner {
                resolved.insert(0, owner.clone());
            }
        } else if parts.len() >= 3 && scope.names.contains(first) {
            return Err("use the alias of a direct dependency");
        }
        Ok(resolved)
    }

    pub(crate) fn local_only(&self) -> bool {
        self.package
            .as_ref()
            .is_some_and(|scope| scope.owner.is_some())
    }

    /// Spell a loaded module as the importing file sees it.
    pub(crate) fn visible_path(&self, module: &[String], target: &Self) -> Option<Vec<String>> {
        if let Some((prefix, _)) = self.legacy.iter().find(|(_, path)| *path == module) {
            return Some(prefix.clone());
        }
        let Some(scope) = &self.package else {
            return Some(module.to_vec());
        };
        if module.first().is_some_and(|s| s == "std") {
            return Some(module.to_vec());
        }
        let owner = target.package.as_ref().and_then(|s| s.owner.as_ref());
        if owner == scope.owner.as_ref() {
            return Some(if owner.is_some() {
                module.get(1..)?.to_vec()
            } else {
                module.to_vec()
            });
        }
        let owner = owner?;
        let mut path = module.to_vec();
        let alias = scope.aliases.iter().find(|(_, name)| *name == owner)?.0;
        path[0] = alias.clone();
        scope.exported.contains_key(&path).then_some(path)
    }
}
