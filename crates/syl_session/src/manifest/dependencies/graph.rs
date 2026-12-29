//! Resolve identities and edges before scanning package roots. Nested packages
//! must never be included in an ancestor's source tree by accident.
use super::{
    GitDependency, bad, files,
    lock::digest,
    source::{Sources, cache},
};
use crate::{MANIFEST_FILE_NAME, ProjectError, Vfs, manifest::RawManifest};
use serde::Deserialize;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};
use syl_syntax::lexer::{Lexer, TokenKind};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::manifest) struct RawDependency {
    path: Option<String>,
    git: Option<String>,
    rev: Option<String>,
    package: Option<String>,
    version: Option<String>,
}

pub(super) struct Package {
    pub root: PathBuf,
    pub version: String,
    pub raw: RawManifest,
    pub checksum: String,
    pub origin: Option<GitDependency>,
}

impl RawDependency {
    fn location<V: Vfs>(
        &self,
        graph: &Graph<'_, V>,
        manifest: &Path,
        name: &str,
        origin: Option<&GitDependency>,
    ) -> Result<(PathBuf, Option<GitDependency>), ProjectError> {
        match (&self.path, &self.git, &self.rev) {
            (Some(path), None, None) => {
                let relative = files::portable_path(manifest, path)?;
                let directory = manifest
                    .parent()
                    .expect("manifest directory")
                    .join(relative);
                let root = graph.vfs.canonicalize(&directory).map_err(|e| {
                    bad(
                        manifest,
                        format!(
                            "cannot resolve dependency `{name}` at {}: {e}",
                            directory.display()
                        ),
                    )
                })?;
                if let Some(pin) = origin {
                    if !root.starts_with(&pin.destination) {
                        return Err(bad(
                            manifest,
                            format!("path dependency `{name}` escapes its Git snapshot"),
                        ));
                    }
                } else if root.starts_with(cache(graph.sources.project)) {
                    return Err(bad(
                        manifest,
                        "path dependencies cannot point into the Git cache",
                    ));
                }
                Ok((root, origin.cloned()))
            }
            (None, Some(git), Some(rev)) => {
                if origin.is_some() && git.starts_with("file:") {
                    return Err(bad(
                        manifest,
                        "a Git package cannot request local repositories",
                    ));
                }
                let pin = GitDependency::new(graph.sources.project, manifest, name, git, rev)?;
                Ok((pin.destination.clone(), Some(pin)))
            }
            _ => Err(bad(
                manifest,
                format!("dependency `{name}` requires either path or both git and rev"),
            )),
        }
    }
}

pub(super) fn aliases(raw: &RawManifest) -> BTreeMap<String, String> {
    raw.dependencies
        .iter()
        .map(|(alias, dep)| (alias.clone(), dep.package.as_ref().unwrap_or(alias).clone()))
        .collect()
}

pub(super) fn identifier(value: &str) -> bool {
    matches!(Lexer::new(value).lex_all().as_deref(),
        Ok([token]) if matches!(&token.kind, TokenKind::Ident(s) if s == value))
}

fn package_name(name: &str) -> bool {
    name != "std" && identifier(name)
}

pub(super) fn resolve<V: Vfs>(
    path: &Path,
    raw: &RawManifest,
    vfs: &V,
    sources: Sources<'_>,
) -> Result<BTreeMap<String, Package>, ProjectError> {
    let mut graph = Graph {
        sources,
        vfs,
        active: vec![Active {
            name: raw.project.name.clone().unwrap_or_else(|| "<root>".into()),
            manifest: path.into(),
            description: path.display().to_string(),
        }],
        packages: BTreeMap::new(),
    };
    graph.visit(path, raw, None)?;
    Ok(graph.packages)
}

struct Active {
    name: String,
    manifest: PathBuf,
    description: String,
}

struct Graph<'a, V> {
    sources: Sources<'a>,
    vfs: &'a V,
    active: Vec<Active>,
    packages: BTreeMap<String, Package>,
}

impl<V: Vfs> Graph<'_, V> {
    fn visit(
        &mut self,
        path: &Path,
        raw: &RawManifest,
        origin: Option<&GitDependency>,
    ) -> Result<(), ProjectError> {
        if self.active.len() > 128 {
            return Err(bad(path, "dependency graph exceeds 128 levels"));
        }
        for (alias, spec) in &raw.dependencies {
            let name = spec.package.as_ref().unwrap_or(alias);
            if !package_name(name) || !package_name(alias) {
                return Err(bad(
                    path,
                    format!(
                        "dependency `{alias}` and package `{name}` must be Syl identifiers other than `std`"
                    ),
                ));
            }
            if let Some(version) = &spec.version {
                check_version(path, name, version)?;
            }
            let (root, source) = spec.location(self, path, name, origin)?;
            let manifest = root.join(MANIFEST_FILE_NAME);
            if let Some(index) = self.active.iter().position(|p| p.manifest == manifest) {
                let mut cycle: Vec<_> = self.active[index..]
                    .iter()
                    .map(|p| p.name.as_str())
                    .collect();
                cycle.push(&self.active[index].name);
                return Err(ProjectError::DependencyCycle {
                    chain: cycle.join(" -> "),
                });
            }
            if let Some(previous) = self.active.iter().find(|p| p.name == *name) {
                return Err(ProjectError::DependencyConflict {
                    name: name.clone(),
                    first: previous.description.clone(),
                    second: describe(&root, source.as_ref()),
                });
            }
            if self.sources.project.starts_with(&root) {
                return Err(bad(
                    path,
                    format!("package `{name}` cannot contain the root project"),
                ));
            }
            if let Some(previous) = self.packages.get(name) {
                if previous.root != root {
                    return Err(ProjectError::DependencyConflict {
                        name: name.clone(),
                        first: describe(&previous.root, previous.origin.as_ref()),
                        second: describe(&root, source.as_ref()),
                    });
                }
                check_pin(name, &previous.version, spec)?;
                continue;
            }
            if spec.git.is_some()
                && let Some(pin) = &source
            {
                self.sources.materialize(self.vfs, pin)?;
            }
            let text = files::read_regular(self.vfs, &manifest)?;
            let checksum = digest(&text);
            if let Some(pin) = &source {
                self.sources.verify_manifest(name, pin, &checksum)?;
            }
            let child = RawManifest::parse(&manifest, &text)?;
            let actual = child.project.name.as_deref().unwrap_or("<unnamed>");
            if actual != name {
                return Err(bad(
                    path,
                    format!(
                        "dependency `{alias}` expects package `{name}` but {} declares `{actual}`",
                        manifest.display()
                    ),
                ));
            }
            if !child.paths.std_roots.is_empty()
                || !child.paths.package_roots.is_empty()
                || !child.paths.opaque_summaries.is_empty()
            {
                return Err(bad(
                    &manifest,
                    "std_roots, package_roots and trusted opaque_summaries may only be configured by the root project",
                ));
            }
            let Some(version) = child.project.version.clone() else {
                return Err(bad(&manifest, "a dependency must declare project.version"));
            };
            check_version(&manifest, name, &version)?;
            check_pin(name, &version, spec)?;
            self.active.push(Active {
                name: name.clone(),
                manifest: manifest.clone(),
                description: describe(&root, source.as_ref()),
            });
            self.visit(&manifest, &child, source.as_ref())?;
            self.active.pop();
            self.packages.insert(
                name.clone(),
                Package {
                    root,
                    version,
                    raw: child,
                    checksum,
                    origin: source,
                },
            );
        }
        Ok(())
    }
}

fn describe(root: &Path, origin: Option<&GitDependency>) -> String {
    origin.map_or_else(
        || root.display().to_string(),
        |pin| format!("{} @ {}", pin.git, pin.rev),
    )
}

fn check_version(path: &Path, name: &str, version: &str) -> Result<(), ProjectError> {
    semver::Version::parse(version).map_err(|_| {
        bad(
            path,
            format!("package `{name}` needs an exact semantic version, got `{version}`"),
        )
    })?;
    Ok(())
}

fn check_pin(name: &str, version: &str, spec: &RawDependency) -> Result<(), ProjectError> {
    if let Some(requested) = &spec.version
        && requested != version
    {
        return Err(ProjectError::DependencyConflict {
            name: name.into(),
            first: format!("required {requested}"),
            second: format!("found {version}"),
        });
    }
    Ok(())
}
