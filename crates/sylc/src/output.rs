//! Shared output handling for generated files and command results.

use crate::{cli_error, project_error_io};
use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};
use syl_span::Diagnostic;

pub(crate) fn write_stdout(text: &str) -> Result<(), Box<Diagnostic>> {
    io::stdout()
        .lock()
        .write_all(text.as_bytes())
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
                let name = destination.file_name().ok_or(err)?;
                return Ok(parent.join(name));
            }
            Err(err) => return Err(err),
        }
    }
}

/// Probe a path without reading its contents, or inspect the file we actually
/// opened for writing. Only the identity value survives the probe.
#[cfg(unix)]
fn file_identity(path: &Path, opened: Option<&fs::File>) -> io::Result<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    let metadata = match opened {
        Some(file) => file.metadata()?,
        None => fs::metadata(path)?,
    };
    Ok((metadata.dev(), metadata.ino()))
}

#[cfg(windows)]
fn file_identity(path: &Path, opened: Option<&fs::File>) -> io::Result<(u64, u64)> {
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
fn file_identity(path: &Path, _opened: Option<&fs::File>) -> io::Result<PathBuf> {
    fs::canonicalize(path)
}

/// Preflight the entire bundle. Never reopen a checked file by name for truncation.
pub(crate) fn write_outputs<'a>(
    outputs: Vec<(PathBuf, &str)>,
    protected: impl Iterator<Item = &'a Path>,
) -> Result<(), Box<Diagnostic>> {
    use std::collections::{HashMap, HashSet};

    let conflict = |input: &Path| {
        cli_error(
            "E_CLI",
            format!("refusing to overwrite input {}", input.display()),
        )
    };
    let mut inputs = HashSet::new();
    let mut identities = HashMap::new();
    for input in protected {
        let canonical = fs::canonicalize(input).map_err(project_error_io)?;
        if inputs.insert(canonical) {
            identities.insert(file_identity(input, None).map_err(project_error_io)?, input);
        }
    }

    // Check all aliases, including a custom filelist, using metadata only.
    // A read-only source must report an input collision before any write open.
    let mut targets = HashSet::new();
    let mut existing = HashMap::new();
    let mut plan = Vec::new();
    for (path, text) in outputs {
        let target = output_target(&path).map_err(project_error_io)?;
        if inputs.contains(&target) {
            return Err(conflict(&target));
        }
        let collision = || {
            cli_error(
                "E_CLI",
                format!(
                    "output or filelist path collides with a generated module: {}",
                    path.display()
                ),
            )
        };
        if !targets.insert(target.clone()) {
            return Err(collision());
        }
        let exists = match file_identity(&target, None) {
            Ok(identity) => {
                if let Some(input) = identities.get(&identity) {
                    return Err(conflict(input));
                }
                if existing.insert(identity, plan.len()).is_some() {
                    return Err(collision());
                }
                true
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => false,
            Err(err) => return Err(project_error_io(err)),
        };
        plan.push((target, text, exists));
    }

    // Open one file at a time, without truncation. Recheck the open file
    // against the entire plan so a path swap cannot redirect the write.
    for (index, (target, text, exists)) in plan.into_iter().enumerate() {
        let mut file = fs::File::options()
            .write(true)
            .create_new(!exists)
            .open(&target)
            .map_err(project_error_io)?;
        let identity = file_identity(&target, Some(&file)).map_err(project_error_io)?;
        if let Some(input) = identities.get(&identity) {
            return Err(conflict(input));
        }
        if existing.get(&identity).copied() != exists.then_some(index) {
            return Err(cli_error(
                "E_CLI",
                format!("output changed during preflight: {}", target.display()),
            ));
        }
        if exists {
            file.set_len(0).map_err(project_error_io)?;
        }
        file.write_all(text.as_bytes()).map_err(|err| {
            cli_error(
                "E_IO",
                format!("failed to write {}: {err}", target.display()),
            )
        })?;
    }
    Ok(())
}
