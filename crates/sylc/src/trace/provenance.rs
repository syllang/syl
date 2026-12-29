//! The versioned digest covers the logical source set and evaluated top
//! specialization. Paths on the host, VCD timestamps and stimuli are excluded.
use super::Result;
use crate::{cli_error, source_map::sha256};
use serde::Serialize;
use std::{
    io::{self, Write},
    path::Path,
};
use syl_session::AnalysisSnapshot;
use syl_sim::{ParamValue, SimDesign, vcd::write_source_digest};

const VERSION: u32 = 1;

/// Wrap the output before passing it to any native VCD writer. This leaves
/// waveform consumers that do not understand the header comment unaffected.
pub(crate) fn with_provenance<W: Write>(
    mut out: W,
    snapshot: &AnalysisSnapshot,
    design: &SimDesign,
) -> io::Result<W> {
    let digest = source_digest(snapshot, design)?;
    write_source_digest(&mut out, VERSION, &digest)?;
    Ok(out)
}

pub(super) fn source_digest(snapshot: &AnalysisSnapshot, design: &SimDesign) -> io::Result<String> {
    let family = design
        .instances
        .first()
        .and_then(|instance| design.families.get(instance.template.0))
        .ok_or_else(|| io::Error::other("missing simulation top"))?;
    let mut files = Vec::new();
    for source in snapshot.files() {
        let file = snapshot
            .source_map()
            .file(source.source_id())
            .ok_or_else(|| io::Error::other("missing simulation source"))?;
        files.push((source.module_path(), sha256(file.text().as_bytes())));
    }
    files.sort_unstable();
    let parameters = family
        .parameters
        .iter()
        .map(|(name, value)| {
            let value = match *value {
                ParamValue::Nat(n) => serde_json::Value::from(n),
                ParamValue::Bool(b) => serde_json::Value::from(b),
            };
            (name, value)
        })
        .collect::<Vec<_>>();
    let bytes = serde_json::to_vec(&(VERSION, &family.module, parameters, files))?;
    Ok(sha256(&bytes))
}

#[derive(Clone, Serialize)]
pub(super) struct Provenance {
    pub status: &'static str,
    schema_version: Option<u32>,
    sha256: Option<String>,
}

impl Provenance {
    pub fn check(
        file: &Path,
        recorded: Option<(u32, &str)>,
        expected: Option<&str>,
    ) -> Result<Self> {
        let status = if let (Some((version, digest)), Some(expected)) = (recorded, expected) {
            if version != VERSION {
                return Err(cli_error(
                    "E_TRACE_STALE",
                    format!(
                        "{}: unsupported source digest version {version}",
                        file.display()
                    ),
                ));
            }
            if digest != expected {
                return Err(cli_error(
                    "E_TRACE_STALE",
                    format!(
                        "{}: stale VCD source digest. Check the source files, top and parameters or regenerate the waveform",
                        file.display()
                    ),
                ));
            }
            "verified"
        } else {
            "unverified"
        };
        Ok(Self {
            status,
            schema_version: recorded.map(|(version, _)| version),
            sha256: recorded.map(|(_, digest)| digest.to_owned()),
        })
    }
}
