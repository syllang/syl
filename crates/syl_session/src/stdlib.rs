use crate::ProjectConfig;
use std::{
    env, fs, io,
    path::{Path, PathBuf},
};
use tempfile::TempDir;

const EMBEDDED: &[(&str, &str)] = include!(concat!(env!("OUT_DIR"), "/stdlib.rs"));

/// Keep the unpacked snapshot alive for the session, independently of which
/// root the current manifest selects. An open editor can still refer to an
/// inactive file, and switching back must recover its original URI.
#[derive(Debug, Default)]
pub(crate) struct StdRoot {
    selected: Option<PathBuf>,
    embedded: Option<TempDir>,
}

impl StdRoot {
    pub(crate) fn path(&self) -> Option<&Path> {
        self.selected.as_deref()
    }

    pub(crate) fn refresh(&mut self, config: &ProjectConfig) {
        self.selected = if config.no_std() || !config.std_roots().is_empty() {
            None
        } else if let Some(installed) = Self::installed(config) {
            Some(installed)
        } else {
            if self.embedded.is_none() {
                self.embedded = Self::unpack().ok();
            }
            self.embedded.as_ref().map(|dir| dir.path().to_owned())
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
