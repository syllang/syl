//! A readmemh path in emitted RTL is relative to the tool working directory.
//! Preserve it both in the private workspace and in the portable bundle.
use super::{Bundle, Result, error, report, synthesis};
use crate::{project::Analysis, project_error_io, source_map::sha256};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write,
    fs, io,
    path::Path,
};
use syl_session::instance::ResourceSource;
use syl_sim::{SimDesign, SimMem};
use syl_span::Diagnostic;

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

// Yosys can stop reading at the last address, silently losing later
// overwrites. Use the native parser's final sparse state in address order.
// Keep an explicit zero before a short X/Z word. Yosys extends the leading
// unknown digit into otherwise unfilled bits. Avoid redundant high digits
// when multiple memory widths share a single file.
fn canonical_hex(memory: &SimMem) -> String {
    let mut text = String::new();
    let mut next = None;
    for (&address, value) in &memory.initial {
        if next != Some(address) {
            writeln!(text, "@{address:x}").unwrap();
        }
        let digits = value.to_hex();
        let significant = digits.trim_start_matches('0');
        if significant.is_empty()
            || (digits.starts_with('0') && significant.starts_with(['x', 'z']))
        {
            text.push('0');
        }
        writeln!(text, "{significant}").unwrap();
        next = address.checked_add(1);
    }
    text
}

impl Bundle {
    pub(super) fn canonicalize_images(&mut self, design: &SimDesign) -> Result<()> {
        let mut active = BTreeMap::<&str, &SimMem>::new();
        for memory in &design.memories {
            let Some(name) = memory.init_file.as_deref() else {
                continue;
            };
            // A single file may initialize several widths. The native parser
            // checks each use for overflow. Retain its widest zero extension.
            if let Some(other) = active.get(name) {
                let width = memory.width.max(other.width);
                if other.initial.len() != memory.initial.len()
                    || other
                        .initial
                        .iter()
                        .zip(&memory.initial)
                        .any(|((a, x), (b, y))| {
                            a != b || (x != y && x.resized(width) != y.resized(width))
                        })
                {
                    return Err(synthesis::error(format!(
                        "conflicting reads of memory image {name}"
                    )));
                }
                if other.width >= memory.width {
                    continue;
                }
            }
            active.insert(name, memory);
        }
        for image in &mut self.report.memory_images {
            let Some(memory) = active.remove(image.file.as_str()) else {
                // Symbolic RTL retains branches excluded by this specialization.
                continue;
            };
            let (_, contents) = self
                .files
                .iter_mut()
                .find(|(name, _)| *name == image.file)
                .ok_or_else(|| synthesis::error(format!("missing staged image {}", image.file)))?;
            *contents = canonical_hex(memory);
            image.sha256 = sha256(contents.as_bytes());
        }
        if let Some(name) = active.keys().next() {
            return Err(synthesis::error(format!(
                "missing memory image {name} from selected RTL"
            )));
        }
        Ok(())
    }

    pub(super) fn attach_images(
        &mut self,
        analysis: &Analysis,
        names: &[&str],
        diagnostic: impl Fn(&str, String) -> Box<Diagnostic>,
    ) -> Result<()> {
        for &name in names {
            let problem = |message| diagnostic(name, message);
            if !portable(name) {
                return Err(problem(format!(
                    "@mem_init_file requires a portable path relative to the RTL bundle, got {name:?}"
                )));
            }
            let contents = analysis.read_image(name).map_err(problem)?;
            if analysis.resources.source(name) != ResourceSource::Declaration {
                // Templates retain open branches whose dimensions are not
                // yet known. Concrete loads also check every width and depth.
                SimMem::validate_hex_syntax(&contents).map_err(problem)?;
            }
            self.report.memory_images.push(Image {
                file: name.to_owned(),
                sha256: sha256(contents.as_bytes()),
            });
            self.files.push((name.to_owned(), contents.to_string()));
            self.protected.push(analysis.resources.path(name));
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
