//! Source validation and explicit acquisition policy. This layer never starts
//! Git. Only a caller of an explicit fetch/update API supplies a transport.
use super::{DependencyLock, LOCK_FILE_NAME, LockedPackage, bad, files, lock::digest};
use crate::{ProjectError, Vfs, manifest::normalize_lexical};
use std::path::{Path, PathBuf};

/// A validated, immutable Git revision to materialize without checkout hooks.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct GitDependency {
    /// Declared package name.
    pub package: String,
    /// Credential-free HTTPS URL or project-relative `file:` repository.
    pub git: String,
    /// Full commit object ID in lowercase hexadecimal.
    pub rev: String,
    /// Absolute source repository for a local `file:` pin.
    pub local_repository: Option<PathBuf>,
    /// Project-local, revision-specific directory for the verified sources.
    pub destination: PathBuf,
}

type Transport<'a> = &'a dyn Fn(&GitDependency) -> Result<(), ProjectError>;

#[derive(Clone, Copy)]
pub(in crate::manifest) enum Operation<'a> {
    Verify,
    Update(Option<Transport<'a>>),
    Fetch(Transport<'a>),
}

pub(super) struct Sources<'a> {
    pub project: &'a Path,
    pub operation: Operation<'a>,
    pub previous: Option<&'a DependencyLock>,
}

impl GitDependency {
    pub(super) fn new(
        project: &Path,
        manifest: &Path,
        name: &str,
        url: &str,
        rev: &str,
    ) -> Result<Self, ProjectError> {
        if !matches!(rev.len(), 40 | 64) || !rev.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(bad(
                manifest,
                format!(
                    "git dependency `{name}` needs a full 40 or 64 digit hexadecimal commit rev"
                ),
            ));
        }
        let (git, local_repository) = if let Some(raw) = url.strip_prefix("file:") {
            let relative = files::portable_path(manifest, raw)?;
            let path =
                normalize_lexical(&manifest.parent().expect("manifest parent").join(relative));
            let location = if path == project {
                ".".into()
            } else {
                files::location(project, &path)?
            };
            (format!("file:{location}"), Some(path))
        } else {
            let invalid = || {
                bad(
                    manifest,
                    format!(
                        "git dependency `{name}` requires credential-free HTTPS or file:relative/path"
                    ),
                )
            };
            let parsed = url::Url::parse(url).map_err(|_| invalid())?;
            if !url.starts_with("https://")
                || url.contains(['@', '\\'])
                || url.contains(char::is_whitespace)
                || url.contains(char::is_control)
                || parsed.host_str().is_none()
                || parsed.path() == "/"
                || !parsed.username().is_empty()
                || parsed.password().is_some()
                || parsed.query().is_some()
                || parsed.fragment().is_some()
            {
                return Err(invalid());
            }
            (parsed.to_string(), None)
        };
        let rev = rev.to_ascii_lowercase();
        let key = digest(format!("{git}\0{rev}"));
        Ok(Self {
            package: name.into(),
            git,
            rev,
            local_repository,
            destination: cache(project).join(key),
        })
    }
}

pub(super) fn cache(project: &Path) -> PathBuf {
    project.join(".syl").join("deps")
}

impl Sources<'_> {
    fn locked(&self, name: &str, pin: &GitDependency) -> Option<&LockedPackage> {
        self.previous?.packages.iter().find(|p| {
            p.name == name && p.git.as_ref() == Some(&pin.git) && p.rev.as_ref() == Some(&pin.rev)
        })
    }

    // During update, never follow new edges from a locally modified Git
    // manifest. Verify this part of an existing pin before traversing it.
    pub(super) fn verify_manifest(
        &self,
        name: &str,
        pin: &GitDependency,
        checksum: &str,
    ) -> Result<(), ProjectError> {
        if let Some(old) = self.locked(name, pin)
            && old.files.get(crate::MANIFEST_FILE_NAME).map(String::as_str) != Some(checksum)
        {
            return Err(ProjectError::DependencyLock {
                path: self.project.join(LOCK_FILE_NAME),
                message: format!(
                    "manifest of cached Git package `{name}` changed at the same revision, move the modified cache aside and run `sylc deps fetch`"
                ),
            });
        }
        Ok(())
    }

    pub(super) fn materialize<V: Vfs>(
        &self,
        vfs: &V,
        pin: &GitDependency,
    ) -> Result<(), ProjectError> {
        let pinned = self.locked(&pin.package, pin).is_some();
        let exists = vfs.exists(&pin.destination);
        let fetch = match self.operation {
            Operation::Verify => None,
            Operation::Update(fetch) => fetch,
            Operation::Fetch(fetch) => {
                if !pinned {
                    return Err(ProjectError::DependencyLock {
                        path: self.project.join(LOCK_FILE_NAME),
                        message: format!(
                            "no matching lock for {} at {}, review the manifest and run `sylc deps update`",
                            pin.package, pin.rev
                        ),
                    });
                }
                Some(fetch)
            }
        };
        // A previously unlocked directory needs an independent check against
        // the commit. Do not silently bless pre-populated cache contents.
        if !exists || (!pinned && matches!(self.operation, Operation::Update(_))) {
            let Some(fetch) = fetch else {
                return Err(ProjectError::DependencyFetch {
                    package: pin.package.clone(),
                    message: format!(
                        "revision {} unavailable offline, use `sylc deps fetch` with a lock or `sylc deps update` for new pins",
                        pin.rev
                    ),
                });
            };
            fetch(pin)?;
        }
        if vfs.canonicalize(&pin.destination)? != pin.destination {
            return Err(bad(
                &pin.destination,
                "Git cache directories must not contain symlinks",
            ));
        }
        Ok(())
    }
}
