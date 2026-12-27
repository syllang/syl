use crate::{ProjectError, manifest::PackageCatalog};
use std::{collections::BTreeSet, fs, path::Path, path::PathBuf};

#[non_exhaustive]
pub(crate) struct SylFileCollector<'a> {
    out: &'a mut Vec<PathBuf>,
    packages: &'a PackageCatalog,
    visited: BTreeSet<PathBuf>,
}

impl<'a> SylFileCollector<'a> {
    pub(crate) fn new(out: &'a mut Vec<PathBuf>, packages: &'a PackageCatalog) -> Self {
        Self {
            out,
            packages,
            visited: BTreeSet::new(),
        }
    }

    pub(crate) fn collect(&mut self, path: &Path) -> Result<(), ProjectError> {
        self.visit(path, true)
    }

    fn visit(&mut self, path: &Path, explicit: bool) -> Result<(), ProjectError> {
        // Older revisions may remain cached across updates or after the
        // dependency is removed. They never become workspace sources.
        if !explicit && path.ends_with(".syl/deps") {
            return Ok(());
        }
        if !explicit
            && !self.packages.roots().is_empty()
            && self
                .packages
                .contains(
                    &path
                        .canonicalize()
                        .map_err(|source| ProjectError::Canonicalize {
                            path: path.into(),
                            source,
                        })?,
                )
        {
            return Ok(());
        }
        if path.is_file() {
            if path.extension().and_then(|ext| ext.to_str()) == Some("syl") {
                self.out.push(path.to_path_buf());
            }
            return Ok(());
        }
        if let Ok(real) = path.canonicalize()
            && !self.visited.insert(real)
        {
            return Ok(());
        }
        let entries = fs::read_dir(path).map_err(|source| ProjectError::ReadDir {
            path: path.to_path_buf(),
            source,
        })?;
        let mut paths = Vec::new();
        for entry in entries {
            let entry = entry.map_err(|source| ProjectError::ReadDirEntry {
                path: path.to_path_buf(),
                source,
            })?;
            paths.push(entry.path());
        }
        paths.sort();
        for child in paths {
            self.visit(&child, false)?;
        }
        Ok(())
    }
}
