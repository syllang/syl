//! Reproducible path handling and source enumeration for a single package.
use super::{bad, graph, lock::digest};
use crate::{ProjectError, Vfs, manifest::normalize_lexical};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Component, Path, PathBuf},
};

pub(in crate::manifest) fn portable_path<'a>(
    manifest: &Path,
    raw: &'a str,
) -> Result<&'a Path, ProjectError> {
    let path = Path::new(raw);
    if raw.trim().is_empty()
        || raw.contains([':', '\\'])
        || raw.contains(char::is_control)
        || path.has_root()
        || path.is_absolute()
    {
        return Err(bad(
            manifest,
            format!("expected a portable relative path, got `{raw}`"),
        ));
    }
    Ok(path)
}

fn relative(path: &Path) -> Result<String, ProjectError> {
    let raw = path
        .to_str()
        .ok_or_else(|| bad(path, "expected a UTF-8 path"))?;
    let name = raw.replace(std::path::MAIN_SEPARATOR, "/");
    portable_path(path, &name)?;
    Ok(name)
}

pub(crate) fn location(base: &Path, target: &Path) -> Result<String, ProjectError> {
    let common = base
        .ancestors()
        .find(|dir| target.starts_with(dir))
        .ok_or_else(|| bad(target, "package and project must share a filesystem root"))?;
    let mut path = PathBuf::new();
    for _ in base
        .strip_prefix(common)
        .expect("common ancestor")
        .components()
    {
        path.push("..");
    }
    path.push(target.strip_prefix(common).expect("common ancestor"));
    relative(&path)
}

fn inside<V: Vfs>(vfs: &V, root: &Path, raw: &str) -> Result<PathBuf, ProjectError> {
    let local = portable_path(root, raw)?;
    let path = normalize_lexical(&root.join(local));
    if !path.starts_with(root) || path != vfs.canonicalize(&path)? {
        return Err(bad(
            root,
            format!("path `{raw}` escapes its package or contains a symlink"),
        ));
    }
    Ok(path)
}

pub(super) fn read_regular<V: Vfs>(vfs: &V, path: &Path) -> Result<String, ProjectError> {
    if vfs.children(path)?.is_some() {
        return Err(bad(path, "expected a regular file"));
    }
    vfs.read_to_string(path)
}

pub(super) fn ip<V: Vfs>(
    vfs: &V,
    root: &Path,
    files: &[String],
    out: &mut Vec<PathBuf>,
) -> Result<BTreeMap<String, String>, ProjectError> {
    let mut pins = BTreeMap::new();
    for raw in files {
        let path = inside(vfs, root, raw)?;
        let rel = relative(path.strip_prefix(root).expect("inside package"))?;
        if matches!(
            rel.as_str(),
            super::LOCK_FILE_NAME | crate::MANIFEST_FILE_NAME
        ) || path.extension().is_some_and(|ext| ext == "syl")
        {
            return Err(bad(
                &path,
                "IP files must be distinct from manifests, locks and Syl sources",
            ));
        }
        if vfs.children(&path)?.is_some() {
            return Err(bad(&path, "expected a regular IP file"));
        }
        let hash = digest(vfs.read_bytes(&path)?);
        if pins.insert(rel, hash).is_some() {
            return Err(bad(&path, "duplicate IP file"));
        }
        out.push(path);
    }
    Ok(pins)
}

pub(super) struct Source {
    pub path: PathBuf,
    pub module: Vec<String>,
    pub relative: String,
    pub checksum: String,
    pub text: String,
}

pub(super) fn sources<V: Vfs>(
    vfs: &V,
    package: &graph::Package,
    roots: &BTreeSet<PathBuf>,
) -> Result<Vec<Source>, ProjectError> {
    let mut result = Vec::new();
    let default = [".".into()];
    let paths = package
        .raw
        .paths
        .workspace_roots
        .as_deref()
        .unwrap_or(&default);
    for raw in paths {
        let base = inside(vfs, &package.root, raw)?;
        if roots.iter().any(|root| {
            *root != package.root && root.starts_with(&package.root) && base.starts_with(root)
        }) {
            return Err(bad(&base, "source root belongs to another package"));
        }
        let mut queue = vec![base.clone()];
        while let Some(path) = queue.pop() {
            if path != base
                && (roots.contains(&path)
                    || path
                        .file_name()
                        .is_some_and(|name| name == ".git" || name == ".syl"))
            {
                continue;
            }
            if let Some(children) = vfs.children(&path)? {
                queue.extend(children.into_iter().rev());
                continue;
            }
            if path.extension().is_none_or(|ext| ext != "syl") {
                if path == base {
                    return Err(bad(&path, "expected a Syl file or a directory"));
                }
                continue;
            }
            let module_path = if path == base {
                PathBuf::from(path.file_name().expect("source has a name"))
            } else {
                path.strip_prefix(&base)
                    .expect("inside source root")
                    .to_owned()
            };
            let mut module = Vec::new();
            for part in module_path.with_extension("").components() {
                let Component::Normal(name) = part else {
                    return Err(bad(&path, "invalid module path"));
                };
                let Some(segment) = name
                    .to_str()
                    .filter(|name| graph::identifier(name) || matches!(*name, "struct" | "bundle"))
                else {
                    return Err(bad(&path, "module paths must consist of Syl identifiers"));
                };
                module.push(segment.to_string());
            }
            let text = vfs.read_to_string(&path)?;
            result.push(Source {
                relative: relative(path.strip_prefix(&package.root).expect("package source"))?,
                checksum: digest(&text),
                text,
                path,
                module,
            });
        }
    }
    Ok(result)
}
