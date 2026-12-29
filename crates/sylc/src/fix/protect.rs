//! Limit candidates to ordinary, writable workspace source files. The CLI
//! never opens a file for writing, even to probe permissions.
use super::{Result, stale};
use crate::{cli_error, file_identity::FileIdentity, project::ResolvedProject};
use std::{fs, path::Path};
use syl_session::{AnalysisSnapshot, DiagnosticEdit, DocumentUri};

pub(super) fn target(
    project: &ResolvedProject,
    snapshot: &AnalysisSnapshot,
    edit: &DiagnosticEdit,
) -> Result<()> {
    let uri = DocumentUri::new(edit.uri());
    let file = snapshot.file_by_uri(&uri).ok_or_else(stale)?;
    let path = file.path().ok_or_else(stale)?;
    let protected = || {
        cli_error(
            "E_FIX_PROTECTED",
            format!(
                "{} must be a writable workspace source without aliases or links",
                path.display()
            ),
        )
    };
    // Keep the original spelling. The resolver canonicalizes file identities
    // and would otherwise hide symlinks in the input path.
    let mut roots = snapshot
        .workspace()
        .roots()
        .iter()
        .filter(|root| root.canonicalize().is_ok_and(|actual| actual == path));
    let Some(root) = roots.next() else {
        return Err(protected());
    };
    if roots.next().is_some() || !unlinked(root) {
        return Err(protected());
    }
    let under =
        |root: &std::path::PathBuf| root.canonicalize().is_ok_and(|dir| path.starts_with(dir));
    let identity = FileIdentity::at(path).map_err(|_| stale())?;
    if path.ancestors().any(|dir| dir.ends_with(".syl/deps"))
        || project.search_roots().any(under)
        || project.manifest.as_ref().is_some_and(|manifest| {
            !path.starts_with(manifest.root_dir())
                || !manifest.workspace_roots().iter().any(under)
                || manifest.dependency_roots().iter().any(under)
        })
        || project
            .metadata_inputs()
            .any(|input| FileIdentity::at(input).is_ok_and(|key| key == identity))
    {
        return Err(protected());
    }
    let source = snapshot
        .source_map()
        .file(file.source_id())
        .ok_or_else(stale)?;
    if fs::read(path).map_err(|_| stale())? != source.text().as_bytes() {
        return Err(stale());
    }
    Ok(())
}

fn unlinked(path: &Path) -> bool {
    if path
        .ancestors()
        .filter(|p| !p.as_os_str().is_empty())
        .any(|p| !fs::symlink_metadata(p).is_ok_and(|m| !m.is_symlink()))
    {
        return false;
    }
    let Ok(md) = fs::metadata(path) else {
        return false;
    };
    if !md.is_file() || md.permissions().readonly() {
        return false;
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::MetadataExt::nlink(&md) == 1
    }
    #[cfg(windows)]
    {
        fs::File::open(path)
            .and_then(winapi_util::file::information)
            .is_ok_and(|info| info.number_of_links() == 1)
    }
    #[cfg(not(any(unix, windows)))]
    false
}
