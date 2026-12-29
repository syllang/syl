//! Fingerprint the text that was analyzed, including unsaved edits. Source IDs,
//! file enumeration order, and extraction directories are session-local.
use super::{InstanceError, sha256};
use crate::{AnalysisSnapshot, FsVfs, LOCK_FILE_NAME, ProjectManifest};
use serde::{Deserialize, Serialize};

/// Sources are pinned individually. The dependency lock additionally covers
/// unimported modules, package manifests, aliases and third-party IP.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum InputKind {
    Source,
    StandardLibrary,
    Dependency,
    Manifest,
    DependencyLock,
    OpaqueSummary,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct InstanceInput {
    pub kind: InputKind,
    /// Manifest-relative for project files. Standalone and standard library
    /// sources use their logical module paths, independent of installation.
    pub path: String,
    /// Canonical dotted module path when this input was analyzed as Syl.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "super::json::optional_string"
    )]
    pub module: Option<String>,
    /// SHA-256 over the input bytes, or canonical JSON for the verified lock.
    #[serde(deserialize_with = "super::json::digest")]
    pub sha256: String,
}

/// Stable identity of the loaded source set, independent of top selection.
/// Does not cover parameters, external summaries or resource files.
pub fn source_digest(snapshot: &AnalysisSnapshot) -> String {
    let mut entries: Vec<_> = sources(snapshot)
        .map(|(file, source)| {
            let embedded = source.embedded_text().map(|_| source.artifact_uri());
            (file.module_path(), embedded, sha256(source.text()))
        })
        .collect();
    entries.sort_unstable();
    sha256(serde_json::to_vec(&entries).expect("source identities serialize as strings"))
}

fn sources(
    snapshot: &AnalysisSnapshot,
) -> impl Iterator<Item = (&crate::AnalysisFile, &syl_span::SourceFile)> {
    snapshot.files().iter().map(|file| {
        let source = snapshot
            .source_map()
            .file(file.source_id())
            .expect("analyzed file has source text");
        (file, source)
    })
}

pub(super) fn collect(
    snapshot: &AnalysisSnapshot,
    manifest: Option<&ProjectManifest>,
) -> super::Result<Vec<InstanceInput>> {
    let mut inputs = Vec::with_capacity(snapshot.files().len());
    for (file, source) in sources(snapshot) {
        let module = file.module_path();
        let logical = || format!("{}.syl", module.join("/"));
        let (kind, path) = if module.first().is_some_and(|p| p == "std") {
            (InputKind::StandardLibrary, logical())
        } else if let (Some(project), Some(path)) = (manifest, file.path()) {
            let kind = if project
                .dependency_roots()
                .iter()
                .any(|dir| path.starts_with(dir))
            {
                InputKind::Dependency
            } else {
                InputKind::Source
            };
            (
                kind,
                project.relative_path(path).map_err(|e| e.to_string())?,
            )
        } else {
            (InputKind::Source, logical())
        };
        inputs.push(InstanceInput {
            kind,
            path,
            module: Some(module.join(".")),
            sha256: sha256(source.text()),
        });
    }
    if let Some(project) = manifest {
        inputs.push(InstanceInput {
            kind: InputKind::Manifest,
            path: project
                .relative_path(project.manifest_path())
                .map_err(|e| e.to_string())?,
            module: None,
            sha256: project.sha256.clone(),
        });
        if project
            .dependency_inputs()
            .iter()
            .any(|p| p == &project.root_dir().join(LOCK_FILE_NAME))
        {
            let pins = serde_json::to_vec(project.dependency_lock())
                .expect("dependency pins serialize as JSON");
            inputs.push(InstanceInput {
                kind: InputKind::DependencyLock,
                path: LOCK_FILE_NAME.into(),
                module: None,
                sha256: sha256(pins),
            });
        }
        let external = project
            .visit_opaque_summaries(&FsVfs, |path, text| {
                inputs.push(InstanceInput {
                    kind: InputKind::OpaqueSummary,
                    path: project.relative_path(path)?,
                    module: None,
                    sha256: sha256(text),
                });
                Ok(())
            })
            .map_err(|err| err.to_string())?;
        if &external != snapshot.registered_opaque_summaries() {
            return Err(InstanceError::Mismatch(
                "manifest opaque summaries differ from the analyzed snapshot".into(),
            ));
        }
    } else if !snapshot.registered_opaque_summaries().is_empty() {
        return Err(InstanceError::Invalid(
            "external opaque summaries need a manifest for reproducible instances".into(),
        ));
    }
    inputs.sort_unstable();
    if let Some(pair) = inputs
        .windows(2)
        .find(|p| p[0].kind == p[1].kind && p[0].path == p[1].path)
    {
        return Err(InstanceError::Invalid(format!(
            "ambiguous instance input {}",
            pair[0].path
        )));
    }
    Ok(inputs)
}

pub(super) fn difference(expected: &[InstanceInput], actual: &[InstanceInput]) -> String {
    let index = expected
        .iter()
        .zip(actual)
        .take_while(|(a, b)| a == b)
        .count();
    match (expected.get(index), actual.get(index)) {
        (Some(a), Some(b)) if a.path == b.path => format!("input changed: {}", a.path),
        (Some(a), Some(b)) => format!("expected input {}, found {}", a.path, b.path),
        (Some(a), None) => format!("missing input {}", a.path),
        (None, Some(b)) => format!("unexpected input {}", b.path),
        _ => unreachable!("only called for different lists"),
    }
}

// Without a manifest, a file underneath the invocation directory derives
// its module prefix from that directory. A handed-off single file can only
// change that prefix. All other fields still go through exact verification.
pub(super) fn relocate(
    saved: &super::Instance,
    snapshot: &AnalysisSnapshot,
) -> Option<super::Instance> {
    let mut pins = saved
        .inputs()
        .iter()
        .enumerate()
        .filter(|(_, pin)| pin.kind != InputKind::StandardLibrary);
    let (index, pin) = pins.next()?;
    if pins.next().is_some() || pin.kind != InputKind::Source {
        return None;
    }
    let old = pin.module.as_deref()?;
    let (module, name) = saved.top().rsplit_once('.')?;
    if module != old
        || old.split('.').any(str::is_empty)
        || old.contains(['/', '\\', ':'])
        || old.chars().any(char::is_control)
        || pin.path != format!("{}.syl", old.replace('.', "/"))
    {
        return None;
    }
    let mut files = snapshot
        .files()
        .iter()
        .filter(|f| f.module_path().first().is_none_or(|s| s != "std"));
    let parts = files.next()?.module_path();
    if files.next().is_some() || old.rsplit('.').next()? != parts.last()? {
        return None;
    }
    let current = parts.join(".");
    if current == old {
        return None;
    }
    let mut relocated = saved.clone();
    relocated.0.top = format!("{current}.{name}");
    relocated.0.inputs[index].module = Some(current);
    relocated.0.inputs[index].path = format!("{}.syl", parts.join("/"));
    Some(relocated)
}
