use crate::{DocumentOrigin, ProjectConfig, SourceDocument};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    env, fs, io,
    path::{Path, PathBuf},
    sync::LazyLock,
};
use tempfile::TempDir;
use url::Url;

const EMBEDDED: &[(&str, &str)] = include!(concat!(env!("OUT_DIR"), "/stdlib.rs"));

/// Public compiler assets. Only these static bytes may accompany a source map.
pub(crate) struct EmbeddedSource {
    pub uri: String,
    pub text: &'static str,
}

impl EmbeddedSource {
    fn new(path: &Path, text: &'static str) -> Self {
        let mut uri = Url::parse("syl-std:///").expect("embedded standard library URI");
        uri.path_segments_mut()
            .expect("hierarchical URI")
            .pop_if_empty()
            .push(&format!("{:x}", Sha256::digest(text.as_bytes())))
            .extend(
                path.iter()
                    .map(|part| part.to_str().expect("UTF-8 resource path")),
            );
        Self {
            uri: uri.into(),
            text,
        }
    }
}

// Hash once per compiler process, independent of the editor's snapshot count.
static ASSETS: LazyLock<BTreeMap<&Path, EmbeddedSource>> = LazyLock::new(|| {
    EMBEDDED
        .iter()
        .map(|&(name, text)| {
            let path = Path::new(name);
            (path, EmbeddedSource::new(path, text))
        })
        .collect()
});

#[derive(Debug)]
enum SelectedRoot {
    Installed(PathBuf),
    Embedded(PathBuf),
}

/// Keep the unpacked snapshot alive for the session, independently of which
/// root the current manifest selects. An open editor can still refer to an
/// inactive file, and switching back must recover its original URI.
#[derive(Debug, Default)]
pub(crate) struct StdRoot {
    selected: Option<SelectedRoot>,
    embedded: Option<TempDir>,
}

impl StdRoot {
    pub(crate) fn path(&self) -> Option<&Path> {
        match self.selected.as_ref()? {
            SelectedRoot::Installed(path) | SelectedRoot::Embedded(path) => Some(path),
        }
    }

    pub(crate) fn embedded_source(
        &self,
        document: &SourceDocument,
    ) -> Option<&'static EmbeddedSource> {
        let SelectedRoot::Embedded(root) = self.selected.as_ref()? else {
            return None;
        };
        if document.origin() != &DocumentOrigin::Disk {
            return None;
        }
        let name = document.path()?.strip_prefix(root).ok()?;
        ASSETS
            .get(name)
            .filter(|asset| asset.text == document.text())
    }

    pub(crate) fn refresh(&mut self, config: &ProjectConfig) {
        self.selected = if config.no_std() || !config.std_roots().is_empty() {
            None
        } else if let Some(installed) = Self::installed(config) {
            Some(SelectedRoot::Installed(installed))
        } else {
            if self.embedded.is_none() {
                self.embedded = Self::unpack().ok();
            }
            self.embedded
                .as_ref()
                .and_then(|dir| dir.path().canonicalize().ok())
                .map(SelectedRoot::Embedded)
        };
    }

    fn installed(config: &ProjectConfig) -> Option<PathBuf> {
        if let Some(root) = env::var_os("SYL_STD_ROOT").filter(|s| !s.is_empty()) {
            return Some(root.into());
        }
        let exe = env::current_exe().ok();
        for base in config.workspace_roots().iter().chain(exe.iter()) {
            for ancestor in base.ancestors() {
                for suffix in ["share/syl/std", "examples/std"] {
                    let candidate = ancestor.join(suffix);
                    if candidate.is_dir() {
                        return Some(candidate);
                    }
                }
            }
        }
        None
    }

    fn unpack() -> io::Result<TempDir> {
        let dir = tempfile::Builder::new().prefix("syl-std-").tempdir()?;
        for (name, text) in EMBEDDED {
            let path = dir.path().join(name);
            fs::create_dir_all(path.parent().unwrap())?;
            fs::write(path, text)?;
        }
        Ok(dir)
    }
}

#[cfg(test)]
mod tests;
