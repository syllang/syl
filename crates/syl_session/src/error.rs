use std::path::PathBuf;
use thiserror::Error;

/// Errors that can occur during project loading, document operations,
/// and analysis queries.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum ProjectError {
    #[error("invalid text edit for {uri}: {message}")]
    InvalidTextEdit { uri: String, message: String },
    #[error("failed to parse manifest {path}: {message}")]
    ManifestParse { path: PathBuf, message: String },
    #[error("invalid manifest {path}: {message}")]
    ManifestInvalid { path: PathBuf, message: String },
    #[error("invalid dependency at {path}: {message}")]
    Dependency { path: PathBuf, message: String },
    #[error("dependency cycle: {chain}")]
    DependencyCycle { chain: String },
    #[error("conflicting revisions for package `{name}`: {first} and {second}")]
    DependencyConflict {
        name: String,
        first: String,
        second: String,
    },
    #[error("dependency lock {path}: {message}")]
    DependencyLock { path: PathBuf, message: String },
    #[error("cannot fetch dependency `{package}`: {message}")]
    DependencyFetch { package: String, message: String },
    #[error("failed to parse opaque summary {path}: {message}")]
    OpaqueSummaryParse { path: PathBuf, message: String },
    #[error("invalid opaque summary {path}: {message}")]
    OpaqueSummaryInvalid { path: PathBuf, message: String },
    #[error("analysis was cancelled")]
    Cancelled,
    #[error("failed to read {path}: {source}")]
    Read {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("failed to read directory {path}: {source}")]
    ReadDir {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("failed to read entry in {path}: {source}")]
    ReadDirEntry {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("failed to canonicalize {path}: {source}")]
    Canonicalize {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("document is not open: {uri}")]
    DocumentNotOpen { uri: String },
    #[error("stale document version for {uri}: requested {requested}, current {current}")]
    StaleDocumentVersion {
        uri: String,
        requested: u64,
        current: u64,
    },
}

impl ProjectError {
    /// Stable dependency diagnostics shared by the CLI and language server.
    pub fn dependency_code(&self) -> Option<&'static str> {
        match self {
            Self::Dependency { .. } => Some("E_DEPENDENCY"),
            Self::DependencyConflict { .. } => Some("E_DEPENDENCY_CONFLICT"),
            Self::DependencyCycle { .. } => Some("E_DEPENDENCY_CYCLE"),
            Self::DependencyLock { .. } => Some("E_DEPENDENCY_LOCK"),
            Self::DependencyFetch { .. } => Some("E_DEPENDENCY_FETCH"),
            _ => None,
        }
    }
}
