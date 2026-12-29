//! Match each imported cell to the declaration in the loaded snapshot and copy
//! verified RTL under portable names. The original paths stay out of file lists.
use super::{Result, error, identifier};
use crate::{file_identity::FileIdentity, import_sv, project_error_io};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};
use syl_session::AnalysisSnapshot;
use syl_span::SourceId;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct External {
    pub cell: String,
    /// Names in the published filelist, with the generated adapter last.
    pub sources: Vec<String>,
}

pub(super) struct Imports {
    pub bindings: Vec<External>,
    pub files: Vec<(String, String)>,
    pub protected: Vec<PathBuf>,
}

impl Imports {
    pub fn resolve<'a>(
        snapshot: &AnalysisSnapshot,
        paths: &[PathBuf],
        required: impl Iterator<Item = (&'a str, Option<SourceId>)>,
    ) -> Result<Self> {
        let mut bindings = BTreeMap::new();
        for path in paths {
            let binding = import_sv::read_binding(path)?;
            let name = binding.cell.clone();
            if bindings.insert(name.clone(), binding).is_some() {
                return Err(error(format!("duplicate --binding for {name}")));
            }
        }
        let mut protected = Vec::new();
        let mut files = Sources::default();
        let mut cells = Vec::new();
        for (cell, origin) in required {
            let binding = bindings.remove(cell).ok_or_else(|| {
                error(format!(
                    "unbound external module {cell}, supply --binding PATH"
                ))
            })?;
            let source = origin.ok_or_else(|| error(format!("missing origin for {cell}")))?;
            let path = snapshot
                .files()
                .iter()
                .find(|file| file.source_id() == source)
                .and_then(|file| file.path())
                .ok_or_else(|| error(format!("missing declaration path for {cell}")))?;
            if path.canonicalize().map_err(project_error_io)? != binding.declaration
                || snapshot.source_map().file(source).map(|file| file.text())
                    != Some(binding.declaration_text())
            {
                return Err(error(format!(
                    "binding for {cell} does not match the loaded Syl declaration"
                )));
            }
            protected.extend(binding.protected().map(Path::to_owned));
            let mut sources = Vec::new();
            for (i, source) in binding.sources.iter().enumerate() {
                let id = files.intern(&source.path, &source.identity, binding.source_text(i)?)?;
                if let Some(&previous) = sources.last() {
                    files.before(previous, id);
                }
                sources.push(id);
            }
            cells.push((binding.cell, sources));
        }
        if let Some(unused) = bindings.keys().next() {
            return Err(error(format!("unused --binding for {unused}")));
        }
        let (files, names) = files.order()?;
        let bindings = cells
            .into_iter()
            .map(|(cell, sources)| External {
                cell,
                sources: sources.into_iter().map(|id| names[id].clone()).collect(),
            })
            .collect();
        Ok(Self {
            bindings,
            files,
            protected,
        })
    }
}

#[derive(Default)]
struct Sources {
    paths: BTreeMap<PathBuf, FileIdentity>,
    ids: BTreeMap<FileIdentity, usize>,
    files: Vec<Source>,
}

struct Source {
    path: PathBuf,
    text: String,
    pending: usize,
    next: BTreeSet<usize>,
}

fn file_name(index: usize) -> String {
    format!("external.{index}.sv")
}

type File = (String, String);

impl Sources {
    fn intern(&mut self, path: &Path, identity: &FileIdentity, text: &str) -> Result<usize> {
        // Share hard-linked inputs across bindings while rejecting a path
        // replaced between two independently verified snapshots.
        if let Some(previous) = self.paths.insert(path.to_owned(), identity.clone())
            && previous != *identity
        {
            return Err(error(format!(
                "SV source changed during build: {}",
                path.display()
            )));
        }
        let id = self.files.len();
        let existing = *self.ids.entry(identity.clone()).or_insert(id);
        if existing == id {
            self.files.push(Source {
                path: path.to_owned(),
                text: text.to_owned(),
                pending: 0,
                next: BTreeSet::new(),
            });
        } else if self.files[existing].text != text {
            return Err(error(format!(
                "conflicting snapshots of the same SV file at {} and {}",
                self.files[existing].path.display(),
                path.display()
            )));
        }
        Ok(existing)
    }

    fn before(&mut self, first: usize, second: usize) {
        if self.files[first].next.insert(second) {
            self.files[second].pending += 1;
        }
    }

    // Shared sources appear once. Every imported compilation order is preserved.
    // Resolve ties in selected module order, independent of host paths and CLI order.
    fn order(mut self) -> Result<(Vec<File>, Vec<String>)> {
        let mut ready: BTreeSet<_> = self
            .files
            .iter()
            .enumerate()
            .filter_map(|(id, file)| (file.pending == 0).then_some(id))
            .collect();
        let mut names = vec![String::new(); self.files.len()];
        let mut out = Vec::new();
        while let Some(id) = ready.pop_first() {
            let file = &mut self.files[id];
            names[id] = file_name(out.len());
            out.push((names[id].clone(), std::mem::take(&mut file.text)));
            for next in std::mem::take(&mut file.next) {
                self.files[next].pending -= 1;
                if self.files[next].pending == 0 {
                    ready.insert(next);
                }
            }
        }
        if out.len() != self.files.len() {
            return Err(error("conflicting SV compilation orders across bindings"));
        }
        Ok((out, names))
    }
}

pub(super) fn valid_filelist(
    bindings: &[External],
    modules: &[String],
    filelist: &[String],
) -> bool {
    let Some(count) = filelist.len().checked_sub(modules.len()) else {
        return false;
    };
    let (external, generated) = filelist.split_at(count);
    if !external
        .iter()
        .map(String::as_str)
        .eq((0..count).map(file_name))
        || !generated
            .iter()
            .map(String::as_str)
            .eq(modules.iter().map(|m| format!("{m}.sv")))
    {
        return false;
    }
    let positions: BTreeMap<_, _> = external.iter().zip(0..).collect();
    let mut names = BTreeSet::new();
    let mut seen = BTreeSet::new();
    for binding in bindings {
        if !identifier(&binding.cell)
            || !names.insert(&binding.cell)
            || modules.contains(&binding.cell)
            || binding.sources.len() < 2
        {
            return false;
        }
        let mut previous = None;
        for name in &binding.sources {
            let Some(&index) = positions.get(name) else {
                return false;
            };
            if previous.is_some_and(|i| index <= i) {
                return false;
            }
            previous = Some(index);
            seen.insert(index);
        }
    }
    seen.len() == count
}

#[cfg(test)]
#[path = "binding_test.rs"]
mod tests;
