use crate::ProjectConfig;
use std::{
    env, fs, io,
    path::{Path, PathBuf},
};
use tempfile::TempDir;

const EMBEDDED: &[(&str, &str)] = include!(concat!(env!("OUT_DIR"), "/stdlib.rs"));

/// Keep extracted files private to the resolver and stable across snapshots.
/// Ordinary disk documents keep the same UTF-16 mapping and navigation as user files.
#[derive(Debug)]
pub(crate) enum StdRoot {
    Installed(PathBuf),
    Embedded(TempDir),
}
impl StdRoot {
    pub(crate) fn path(&self) -> &Path {
        match self {
            Self::Installed(path) => path,
            Self::Embedded(dir) => dir.path(),
        }
    }

    pub(crate) fn discover(config: &ProjectConfig) -> Option<Self> {
        if config.no_std() || !config.std_roots().is_empty() {
            return None;
        }
        if let Some(root) = env::var_os("SYL_STD_ROOT").filter(|s| !s.is_empty()) {
            return Some(Self::Installed(root.into()));
        }
        let exe = env::current_exe().ok();
        for base in config.workspace_roots().iter().chain(exe.iter()) {
            for ancestor in base.ancestors() {
                for suffix in ["share/syl/std", "examples/std"] {
                    let candidate = ancestor.join(suffix);
                    if candidate.is_dir() {
                        return Some(Self::Installed(candidate));
                    }
                }
            }
        }
        Self::unpack().ok()
    }

    fn unpack() -> io::Result<Self> {
        let dir = tempfile::Builder::new().prefix("syl-std-").tempdir()?;
        for (name, text) in EMBEDDED {
            let path = dir.path().join(name);
            fs::create_dir_all(path.parent().unwrap())?;
            fs::write(path, text)?;
        }
        Ok(Self::Embedded(dir))
    }
}

#[cfg(test)]
mod tests;
