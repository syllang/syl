use crate::ProjectError;
use std::{
    fmt, fs,
    path::{Path, PathBuf},
};

/// Abstract virtual file system — allows plugging in a real FS or a test VFS.
pub trait Vfs: fmt::Debug {
    fn read_to_string(&self, path: &Path) -> Result<String, ProjectError>;

    /// Read passive IP payloads for content verification. Text-only virtual
    /// filesystems may use the default implementation.
    fn read_bytes(&self, path: &Path) -> Result<Vec<u8>, ProjectError> {
        self.read_to_string(path).map(String::into_bytes)
    }

    fn exists(&self, path: &Path) -> bool;

    fn canonicalize(&self, path: &Path) -> Result<PathBuf, ProjectError>;

    /// Return directory children, or `None` for a regular file. Package
    /// enumeration must reject symlinks and special files. A VFS that only
    /// supports legacy manifests need not implement directory traversal.
    fn children(&self, path: &Path) -> Result<Option<Vec<PathBuf>>, ProjectError> {
        Err(ProjectError::ReadDir {
            path: path.into(),
            source: std::io::ErrorKind::Unsupported.into(),
        })
    }
}

/// The real filesystem Vfs implementation (delegates to `std::fs`).
#[derive(Clone, Copy, Debug, Default)]
#[non_exhaustive]
pub struct FsVfs;

impl Vfs for FsVfs {
    fn read_bytes(&self, path: &Path) -> Result<Vec<u8>, ProjectError> {
        fs::read(path).map_err(|source| ProjectError::Read {
            path: path.to_path_buf(),
            source,
        })
    }

    fn read_to_string(&self, path: &Path) -> Result<String, ProjectError> {
        fs::read_to_string(path).map_err(|source| ProjectError::Read {
            path: path.to_path_buf(),
            source,
        })
    }

    fn exists(&self, path: &Path) -> bool {
        path.exists()
    }

    fn canonicalize(&self, path: &Path) -> Result<PathBuf, ProjectError> {
        path.canonicalize()
            .map_err(|source| ProjectError::Canonicalize {
                path: path.to_path_buf(),
                source,
            })
    }

    fn children(&self, path: &Path) -> Result<Option<Vec<PathBuf>>, ProjectError> {
        let kind = fs::symlink_metadata(path)
            .map_err(|source| ProjectError::Read {
                path: path.into(),
                source,
            })?
            .file_type();
        if kind.is_file() {
            return Ok(None);
        }
        if !kind.is_dir() {
            return Err(ProjectError::Dependency {
                path: path.into(),
                message: "expected a regular file or directory, symlinks and special files are not allowed".into(),
            });
        }
        let mut paths = fs::read_dir(path)
            .map_err(|source| ProjectError::ReadDir {
                path: path.into(),
                source,
            })?
            .map(|entry| {
                entry
                    .map(|e| e.path())
                    .map_err(|source| ProjectError::ReadDirEntry {
                        path: path.into(),
                        source,
                    })
            })
            .collect::<Result<Vec<_>, _>>()?;
        paths.sort();
        Ok(Some(paths))
    }
}
