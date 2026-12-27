//! A readmemh path in emitted RTL is relative to the tool working directory.
//! Preserve it both in the private workspace and in the portable bundle.
use super::{Bundle, Result, error, report};
use crate::{project_error_io, source_map::sha256};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeSet, fs, io, path::Path};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Image {
    pub file: String,
    sha256: String,
}

// Generated RTL quotes the exact declared path. Reject absolute, escaping,
// platform-specific and hidden paths instead of rewriting generated source.
fn portable(name: &str) -> bool {
    name.split('/').all(|component| {
        !component.is_empty()
            && !component.starts_with(['.', ' '])
            && !component.ends_with(['.', ' '])
            && component
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b' '))
    })
}

impl Bundle {
    pub(super) fn attach_images(&mut self, paths: &[&str]) -> Result<()> {
        for &name in paths {
            if !portable(name) {
                return Err(error(format!(
                    "@mem_init_file requires a portable path relative to the working directory, got {name:?}"
                )));
            }
            let path = Path::new(name);
            if !path.is_file() {
                return Err(error(format!("expected a memory image file at {name}")));
            }
            let contents = fs::read_to_string(path)
                .map_err(|e| error(format!("cannot read memory image {name}: {e}")))?;
            self.report.memory_images.push(Image {
                file: name.to_owned(),
                sha256: sha256(contents.as_bytes()),
            });
            self.files.push((name.to_owned(), contents));
            self.protected.push(path.to_owned());
        }
        validate(&self.report.memory_images, &self.report.filelist).map_err(|e| error(e.message))
    }
}

pub(super) fn validate(images: &[Image], filelist: &[String]) -> Result<()> {
    if images.is_empty() {
        return Ok(());
    }
    // Reserve all tool outputs even when synthesizing into an existing bundle.
    let reserved: BTreeSet<_> = [
        "report.json",
        "filelist.f",
        "interface.md",
        "board.toml",
        "board.pcf",
        "board.sdc",
        "synth.ys",
        "rtl.json",
        "rtl-path.txt",
        "netlist.json",
        "yosys.log",
        "nextpnr.log",
        "route.json",
        "routed.asc",
    ]
    .into_iter()
    .map(str::to_owned)
    .chain(filelist.iter().map(|name| name.to_ascii_lowercase()))
    .collect();
    let mut used = BTreeSet::new();
    for image in images {
        let name = image.file.to_ascii_lowercase();
        let root = name.split_once('/').map_or(name.as_str(), |(root, _)| root);
        if !portable(&name)
            || reserved.contains(root)
            || !used.insert(name)
            || image.sha256.len() != 64
            || !image.sha256.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err(report::error(format!(
                "invalid or conflicting memory image {:?}",
                image.file
            )));
        }
    }
    Ok(())
}

pub(super) fn prepare_directories(root: &Path, images: &[Image]) -> Result<()> {
    for image in images {
        let Some((directories, _)) = image.file.rsplit_once('/') else {
            continue;
        };
        let mut path = root.to_owned();
        for component in directories.split('/') {
            path.push(component);
            match fs::symlink_metadata(&path) {
                Ok(meta) if meta.is_dir() => {}
                Err(e) if e.kind() == io::ErrorKind::NotFound => {
                    fs::create_dir(&path).map_err(project_error_io)?;
                }
                Err(e) => return Err(project_error_io(e)),
                Ok(_) => {
                    return Err(error(format!(
                        "refusing non-directory or symlink in memory image output {}",
                        path.display()
                    )));
                }
            }
        }
    }
    Ok(())
}
