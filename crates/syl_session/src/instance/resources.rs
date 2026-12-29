mod image;
mod location;

pub use location::image_diagnostic;

use super::InstanceError;
use crate::{AnalysisSnapshot, ProjectManifest, manifest};
use image::Image;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};
use syl_hw::HwSelection;

/// How a declared image is located. A bare declaration has no pinned bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ResourceSource {
    /// Use the attribute relative to the command working directory, without a pin.
    Declaration,
    /// Use a project manifest entry, relative to its directory.
    Manifest,
    /// Use the caller's explicit replacement, respecting the manifest pin.
    Override,
}

/// One declared image in the selected RTL, including open generate branches.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InstanceResource {
    declared: String,
    source: ResourceSource,
    path: String,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "super::json::optional_digest"
    )]
    sha256: Option<String>,
}

impl InstanceResource {
    /// Exact path written in the memory initialization attribute.
    pub fn declared(&self) -> &str {
        &self.declared
    }

    pub fn source(&self) -> ResourceSource {
        self.source
    }

    /// Portable path relative to the indicated resource origin.
    pub fn path(&self) -> &str {
        &self.path
    }

    /// SHA-256 of the bytes consumed when a source was explicitly selected.
    pub fn sha256(&self) -> Option<&str> {
        self.sha256.as_deref()
    }
}

/// Resource selection and read cache for **one** analysis or build. Create a
/// fresh value for each invocation. Sharing it between instance verification,
/// specialization and staging prevents using different bytes for each step.
#[derive(Default)]
pub struct ResourceInputs<'a> {
    pub(super) manifest: Option<&'a ProjectManifest>,
    cwd: PathBuf,
    overrides: BTreeMap<String, PathBuf>,
    images: Mutex<BTreeMap<PathBuf, Image>>,
}

impl<'a> ResourceInputs<'a> {
    /// Select resources declared by this project. Unmapped declarations
    /// retain the traditional working-directory lookup.
    pub fn new(manifest: Option<&'a ProjectManifest>) -> Self {
        Self {
            manifest,
            ..Self::default()
        }
    }

    /// Explicit paths are relative to `cwd`. Reject ambiguous choices before
    /// touching any files. A default instance uses only project declarations.
    pub fn with_overrides(
        manifest: Option<&'a ProjectManifest>,
        cwd: &Path,
        entries: impl IntoIterator<Item = (String, PathBuf)>,
    ) -> super::Result<Self> {
        let cwd = std::path::absolute(cwd).map_err(|e| e.to_string())?;
        let mut overrides = BTreeMap::new();
        for (declared, path) in entries {
            if declared.trim().is_empty() || path.as_os_str().is_empty() {
                return Err(InstanceError::Invalid(
                    "resource declaration and path must not be empty".into(),
                ));
            }
            if overrides.insert(declared.clone(), cwd.join(path)).is_some() {
                return Err(InstanceError::Invalid(format!(
                    "duplicate resource override {declared:?}"
                )));
            }
        }
        Ok(Self {
            manifest,
            cwd,
            overrides,
            ..Self::default()
        })
    }

    /// Protect these explicit replacements in addition to the project's
    /// [declared resource paths](ProjectManifest::resource_paths).
    pub fn override_paths(&self) -> impl Iterator<Item = &Path> {
        self.overrides.values().map(PathBuf::as_path)
    }

    /// Check the caller's explicit choices against one selected design. The
    /// manifest itself may also configure images for other hardware tops.
    pub fn validate(&self, selection: &HwSelection<'_>) -> super::Result<()> {
        for declared in self.overrides.keys() {
            if selection
                .memory_init_files()
                .binary_search(&declared.as_str())
                .is_err()
            {
                return Err(InstanceError::Invalid(format!(
                    "resource {declared:?} is not declared by the selected top {}",
                    selection.top().name()
                )));
            }
        }
        Ok(())
    }

    /// Determine whether the declaration has an explicit image selection,
    /// even when it points to the same file as the default lookup.
    pub fn source(&self, declared: &str) -> ResourceSource {
        if self.overrides.contains_key(declared) {
            ResourceSource::Override
        } else if self
            .manifest
            .is_some_and(|m| m.resources.contains_key(declared))
        {
            ResourceSource::Manifest
        } else {
            ResourceSource::Declaration
        }
    }

    /// Location used for this declaration. No filesystem access is performed.
    pub fn path(&self, declared: &str) -> PathBuf {
        if let Some(path) = self.overrides.get(declared) {
            path.clone()
        } else if let Some(entry) = self.manifest.and_then(|m| m.resources.get(declared)) {
            entry.path.clone()
        } else {
            self.cwd.join(declared)
        }
    }

    /// Load an image once and enforce its SHA-256 pin before decoding as UTF-8.
    /// A configured path never falls back to an identically named file.
    pub fn read(&self, declared: &str) -> Result<Arc<str>, String> {
        self.image(declared).map(|image| image.text)
    }

    fn image(&self, declared: &str) -> Result<Image, String> {
        let path = self.path(declared);
        let pin = self
            .manifest
            .and_then(|m| m.resources.get(declared))
            .and_then(|entry| entry.sha256.as_deref());
        let failure = |message| {
            format!(
                "cannot read memory image {declared:?} at {}: {message}",
                path.display()
            )
        };
        let mut images = self.images.lock().expect("resource cache poisoned");
        if let Some(image) = images.get(&path) {
            image::verify(pin, &image.digest).map_err(failure)?;
            return Ok(image.clone());
        }
        let image = Image::load(&path, pin).map_err(failure)?;
        images.insert(path, image.clone());
        Ok(image)
    }

    pub(super) fn collect(
        &self,
        snapshot: &AnalysisSnapshot,
        selection: &HwSelection<'_>,
    ) -> super::Result<Vec<InstanceResource>> {
        self.validate(selection)?;
        selection
            .memory_init_files()
            .iter()
            .map(|&declared| {
                self.record(declared)
                    .map_err(|message| location::problem(snapshot, selection, declared, message))
            })
            .collect()
    }

    fn record(&self, declared: &str) -> Result<InstanceResource, String> {
        if declared.trim().is_empty()
            || declared.starts_with('/')
            || declared.contains([':', '\\'])
            || declared.contains(char::is_control)
        {
            return Err(format!(
                "instance resource must be a portable relative path: {declared}"
            ));
        }
        let source = self.source(declared);
        if source == ResourceSource::Declaration {
            return Ok(InstanceResource {
                declared: declared.into(),
                source: ResourceSource::Declaration,
                path: declared.into(),
                sha256: None,
            });
        };
        let image = self.image(declared)?;
        let path = match (source, self.manifest) {
            (ResourceSource::Manifest, Some(project)) => {
                project.relative_path(&project.resources[declared].path)
            }
            (_, Some(project)) => project.relative_path(&image.canonical),
            (_, None) => manifest::location(&self.cwd, &image.canonical),
        }
        .map_err(|e| e.to_string())?;
        Ok(InstanceResource {
            declared: declared.into(),
            source,
            path,
            sha256: Some(image.digest),
        })
    }

    pub(super) fn difference(
        &self,
        snapshot: &AnalysisSnapshot,
        top: &str,
        saved: &[InstanceResource],
        current: &[InstanceResource],
    ) -> InstanceError {
        if let Some(selection) = snapshot.hwir().and_then(|hw| hw.select_top(top).ok()) {
            for (old, new) in saved.iter().zip(current) {
                if old != new && old.declared == new.declared {
                    let path = self.path(new.declared());
                    let message = if old.source == ResourceSource::Override
                        && new.source != ResourceSource::Override
                    {
                        format!(
                            "missing explicit resource override for {:?}",
                            new.declared()
                        )
                    } else if let (Some(expected), Some(actual)) = (old.sha256(), new.sha256())
                        && expected != actual
                    {
                        format!(
                            "SHA-256 mismatch for {:?} at {}, expected {expected}, found {actual}",
                            new.declared(),
                            path.display()
                        )
                    } else {
                        format!(
                            "resource source or path changed for {:?} at {}",
                            new.declared(),
                            path.display()
                        )
                    };
                    return location::problem(
                        snapshot,
                        &selection,
                        new.declared(),
                        format!("instance mismatch: {message}"),
                    );
                }
            }
        }
        InstanceError::Mismatch("resource declarations changed".into())
    }
}
