//! Shared output handling for generated files and command results.

use crate::{cli_error, project_error_io};
use std::{
    collections::{HashMap, HashSet},
    fmt, fs,
    io::{self, Write},
    path::{Path, PathBuf},
};
use syl_span::Diagnostic;

pub(crate) fn write_stdout(text: &str) -> Result<(), Box<Diagnostic>> {
    write_stdout_args(format_args!("{text}"))
}

pub(crate) fn write_stdout_line(line: impl fmt::Display) -> Result<(), Box<Diagnostic>> {
    write_stdout_args(format_args!("{line}\n"))
}

fn write_stdout_args(args: fmt::Arguments<'_>) -> Result<(), Box<Diagnostic>> {
    let mut out = io::stdout().lock();
    out.write_fmt(args)
        .and_then(|()| out.flush())
        .map_err(|err| cli_error("E_IO", format!("failed to write stdout: {err}")))
}

/// Resolve an output destination even if its final file has yet to be created.
fn output_target(path: &Path) -> io::Result<PathBuf> {
    let mut destination = path.to_owned();
    loop {
        match fs::canonicalize(&destination) {
            Ok(target) => return Ok(target),
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(err) => return Err(err),
        }
        let parent = destination
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let parent = fs::canonicalize(parent)?;
        match fs::read_link(&destination) {
            Ok(target) => destination = parent.join(target),
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                // A trailing separator or "/." requires a directory. Do not
                // silently strip it and create a file in its place.
                let name = destination
                    .file_name()
                    .filter(|name| {
                        destination
                            .as_os_str()
                            .as_encoded_bytes()
                            .ends_with(name.as_encoded_bytes())
                    })
                    .ok_or(err)?;
                return Ok(parent.join(name));
            }
            Err(err) => return Err(err),
        }
    }
}

#[cfg(any(unix, windows))]
type FileIdentity = (u64, u64);
#[cfg(not(any(unix, windows)))]
type FileIdentity = PathBuf;

/// Probe a path without reading its contents, or inspect the file we actually
/// opened for writing. Only the identity value survives the probe.
#[cfg(unix)]
fn file_identity(path: &Path, opened: Option<&fs::File>) -> io::Result<FileIdentity> {
    use std::os::unix::fs::MetadataExt;
    let metadata = match opened {
        Some(file) => file.metadata()?,
        None => fs::metadata(path)?,
    };
    Ok((metadata.dev(), metadata.ino()))
}

#[cfg(windows)]
fn file_identity(path: &Path, opened: Option<&fs::File>) -> io::Result<FileIdentity> {
    use std::os::windows::fs::OpenOptionsExt;
    // Request metadata access only, including for directory inputs.
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
    let probe;
    let file = match opened {
        Some(file) => file,
        None => {
            probe = fs::File::options()
                .access_mode(0)
                .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
                .open(path)?;
            &probe
        }
    };
    let info = winapi_util::file::information(file)?;
    Ok((info.volume_serial_number(), info.file_index()))
}

#[cfg(not(any(unix, windows)))]
fn file_identity(path: &Path, _opened: Option<&fs::File>) -> io::Result<FileIdentity> {
    fs::canonicalize(path)
}

#[derive(Debug)]
pub(crate) enum OutputError {
    Input(PathBuf),
    Changed(PathBuf),
    Io(io::Error),
}

impl From<io::Error> for OutputError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl fmt::Display for OutputError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Input(path) => write!(f, "refusing to overwrite input {}", path.display()),
            Self::Changed(path) => write!(f, "output changed during preflight: {}", path.display()),
            Self::Io(error) => error.fmt(f),
        }
    }
}

impl OutputError {
    pub(crate) fn diagnostic(self) -> Box<Diagnostic> {
        match self {
            Self::Io(error) => project_error_io(error),
            _ => cli_error("E_CLI", self.to_string()),
        }
    }
}

/// Keep metadata only, even for projects with many more inputs than file descriptors.
struct Inputs<'a> {
    paths: HashSet<PathBuf>,
    identities: HashMap<FileIdentity, &'a Path>,
}

impl<'a> Inputs<'a> {
    fn collect(paths: impl Iterator<Item = &'a Path>) -> io::Result<Self> {
        let mut inputs = Self {
            paths: HashSet::new(),
            identities: HashMap::new(),
        };
        for path in paths {
            if inputs.paths.insert(fs::canonicalize(path)?) {
                inputs.identities.insert(file_identity(path, None)?, path);
            }
        }
        Ok(inputs)
    }

    fn resolve(&self, path: &Path) -> Result<Destination, OutputError> {
        let target = output_target(path)?;
        if self.paths.contains(&target) {
            return Err(OutputError::Input(target));
        }
        let existing = match file_identity(&target, None) {
            Ok(identity) => {
                if let Some(input) = self.identities.get(&identity) {
                    return Err(OutputError::Input(input.to_path_buf()));
                }
                if !fs::metadata(&target)?.is_file() {
                    return Err(io::Error::other(format!(
                        "output is not a regular file: {}",
                        path.display()
                    ))
                    .into());
                }
                Some(identity)
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(error.into()),
        };
        Ok(Destination { target, existing })
    }
}

/// A single, preflighted destination. Planning never creates or truncates a file.
/// Streaming commands can defer opening until they actually have data to write.
pub(crate) struct Destination {
    target: PathBuf,
    existing: Option<FileIdentity>,
}

impl Destination {
    pub(crate) fn plan<'a>(
        path: &Path,
        protected: impl Iterator<Item = &'a Path>,
    ) -> Result<Self, OutputError> {
        Inputs::collect(protected)?.resolve(path)
    }

    fn open_untruncated(&self) -> Result<fs::File, OutputError> {
        let file = fs::File::options()
            .write(true)
            .create_new(self.existing.is_none())
            .open(&self.target)
            .map_err(|error| {
                io::Error::new(
                    error.kind(),
                    format!("cannot open {} for writing: {error}", self.target.display()),
                )
            })?;
        if let Some(expected) = &self.existing
            && &file_identity(&self.target, Some(&file))? != expected
        {
            return Err(OutputError::Changed(self.target.clone()));
        }
        Ok(file)
    }

    pub(crate) fn open(self) -> Result<fs::File, OutputError> {
        // New files require exclusive creation. For existing files, recheck the
        // actual handle against the approved identity before any truncation.
        let file = self.open_untruncated()?;
        if self.existing.is_some() {
            file.set_len(0)?;
        }
        Ok(file)
    }
}

/// Remove new files if a later create or write fails. Tracking identities
/// lets us close files immediately and skip paths that have since changed.
#[derive(Default)]
struct NewOutputs<'a> {
    files: Vec<(&'a Path, FileIdentity)>,
}

impl<'a> NewOutputs<'a> {
    fn record(&mut self, path: &'a Path, file: &fs::File) -> io::Result<()> {
        self.files.push((path, file_identity(path, Some(file))?));
        Ok(())
    }

    fn commit(mut self) {
        self.files.clear();
    }
}

impl Drop for NewOutputs<'_> {
    fn drop(&mut self) {
        for (path, expected) in self.files.drain(..) {
            if !path.is_symlink() && file_identity(path, None).is_ok_and(|id| id == expected) {
                let _ = fs::remove_file(path);
            }
        }
    }
}

/// Check all inputs and output aliases before writing any part of a bundle.
/// Open one file at a time, without requiring read access to old outputs.
/// Updates to existing files happen in place and cannot undo a partial write.
pub(crate) fn write_outputs<'a>(
    outputs: Vec<(PathBuf, &str)>,
    protected: impl Iterator<Item = &'a Path>,
) -> Result<(), Box<Diagnostic>> {
    write_conditional_outputs(
        outputs
            .into_iter()
            .map(|(path, text)| (path, Some(text)))
            .collect(),
        protected,
        "output or filelist path collides with a generated module",
    )
}

/// Resolve every requested path together. A conditional artifact without
/// content still participates in alias checks and is never opened.
pub(crate) fn write_conditional_outputs<'a>(
    outputs: Vec<(PathBuf, Option<&str>)>,
    protected: impl Iterator<Item = &'a Path>,
    collision: &str,
) -> Result<(), Box<Diagnostic>> {
    let inputs = Inputs::collect(protected).map_err(project_error_io)?;
    let plan = outputs
        .iter()
        .map(|(path, _)| inputs.resolve(path))
        .collect::<Result<Vec<_>, _>>()
        .map_err(OutputError::diagnostic)?;
    let mut targets = HashSet::new();
    let mut identities = HashSet::new();
    for ((path, _), destination) in outputs.iter().zip(&plan) {
        if !targets.insert(&destination.target)
            || destination
                .existing
                .as_ref()
                .is_some_and(|id| !identities.insert(id))
        {
            return Err(cli_error(
                "E_CLI",
                format!("{collision}: {}", path.display()),
            ));
        }
    }

    // Probe write permissions only after ruling out all input aliases. Drop
    // each handle immediately to keep the descriptor count bounded. The final
    // write still checks its own handle in case the path changed meanwhile.
    if plan.len() > 1 {
        for ((_, text), destination) in outputs.iter().zip(&plan) {
            if text.is_none() || destination.existing.is_none() {
                continue;
            }
            drop(
                destination
                    .open_untruncated()
                    .map_err(OutputError::diagnostic)?,
            );
        }
    }

    // Use exclusive creation at the real destination to honor directory ACLs
    // and quotas. Finish new files before changing any previous output.
    let planned = outputs.iter().zip(&plan);
    let missing = planned.clone().filter(|(_, file)| file.existing.is_none());
    let existing = planned.filter(|(_, file)| file.existing.is_some());
    let mut created = NewOutputs::default();
    for ((path, text), destination) in missing.chain(existing) {
        let Some(text) = text else { continue };
        let mut file = destination
            .open_untruncated()
            .map_err(OutputError::diagnostic)?;
        if destination.existing.is_none() {
            created
                .record(&destination.target, &file)
                .map_err(project_error_io)?;
        }
        let failed = |error| {
            cli_error(
                "E_IO",
                format!("failed to write {}: {error}", path.display()),
            )
        };
        file.write_all(text.as_bytes()).map_err(failed)?;
        // Preserve old bytes if the filesystem rejects the first write.
        if destination.existing.is_some() {
            file.set_len(text.len() as u64).map_err(failed)?;
        }
    }
    created.commit();
    Ok(())
}

#[cfg(test)]
#[path = "output_tests.rs"]
mod tests;
