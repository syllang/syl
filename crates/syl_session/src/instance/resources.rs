use super::InstanceError;
use serde::{Deserialize, Serialize};
use syl_hw::HwSelection;

/// How a declared image is located. A bare declaration has no pinned bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ResourceSource {
    Declaration,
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

    /// Pinned image content, if supplied by the project.
    pub fn sha256(&self) -> Option<&str> {
        self.sha256.as_deref()
    }
}

pub(super) fn collect(selection: &HwSelection<'_>) -> super::Result<Vec<InstanceResource>> {
    selection
        .memory_init_files()
        .iter()
        .map(|&declared| {
            if declared.trim().is_empty()
                || declared.starts_with('/')
                || declared.contains([':', '\\'])
                || declared.contains(char::is_control)
            {
                return Err(InstanceError::Invalid(format!(
                    "instance resource must be a portable relative path: {declared}"
                )));
            }
            Ok(InstanceResource {
                declared: declared.into(),
                source: ResourceSource::Declaration,
                path: declared.into(),
                sha256: None,
            })
        })
        .collect()
}
