use super::{Links, Result, TraceArgs, error, provenance::Provenance, report::Recording};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io::{BufReader, Read},
    path::Path,
};
use syl_sim::vcd::{VcdReader, VcdSignal};

pub(super) struct Binding {
    pub raw: String,
    pub signal: VcdSignal,
}

/// VCD path resolution, provenance and report metadata stay with the host.
/// The comparison engine consumes the readers directly after selection.
pub(super) struct Input<R = File> {
    pub reader: VcdReader<BufReader<R>>,
    pub source: Source,
    pub bindings: BTreeMap<String, Binding>,
    pub clock: Option<String>,
}

pub(super) struct Source {
    file: String,
    scope: Option<String>,
    provenance: Provenance,
    unmapped: usize,
    timescale_fs: Option<u64>,
}

impl Input {
    pub fn open(
        file: &Path,
        scope: Option<&str>,
        options: &TraceArgs,
        links: Option<&Links<'_>>,
    ) -> Result<Self> {
        let reader = File::open(file).map_err(|err| error(format!("{}: {err}", file.display())))?;
        Self::from_reader(file, reader, scope, options, links)
    }
}

impl<R: Read> Input<R> {
    pub fn from_reader(
        file: &Path,
        reader: R,
        scope: Option<&str>,
        options: &TraceArgs,
        links: Option<&Links<'_>>,
    ) -> Result<Self> {
        let fail = |err| error(format!("{}: {err}", file.display()));
        let mut reader = VcdReader::new(BufReader::new(reader)).map_err(fail)?;
        let timescale_fs = reader.timescale_fs();
        let provenance = Provenance::check(
            file,
            reader.source_digest(),
            links.map(|links| links.digest.as_str()),
        )?;
        let mut unmapped = 0;
        let mut bindings = BTreeMap::new();
        let prefix = scope.map(|s| format!("{s}.")).unwrap_or_default();
        let requested: BTreeSet<_> = options.signals.iter().map(String::as_str).collect();
        let mut clock = None;
        for (raw, signal) in reader.signals() {
            let Some(path) = raw.strip_prefix(&prefix) else {
                continue;
            };
            let path = if let Some(links) = links {
                let Some(name) =
                    links.resolve(path, signal.width, provenance.status == "verified")?
                else {
                    unmapped += 1;
                    continue;
                };
                name
            } else {
                path
            };
            if Some(path) == options.clock.as_deref() {
                if clock.is_some_and(|(id, _)| id != signal.id) {
                    return Err(error(format!(
                        "{}: ambiguous VCD clock {path}",
                        file.display()
                    )));
                }
                if signal.width != 1 {
                    return Err(error(format!(
                        "{}: clock {raw} is not one bit",
                        file.display()
                    )));
                }
                clock = Some((signal.id, raw));
            }
            if !requested.is_empty() && !requested.contains(path) {
                continue;
            }
            if let Some(previous) = bindings.insert(
                path.to_string(),
                Binding {
                    raw: raw.clone(),
                    signal: signal.clone(),
                },
            ) && previous.signal.id != signal.id
            {
                return Err(error(format!(
                    "{}: {} and {raw} map to the same Syl path {path}",
                    file.display(),
                    previous.raw
                )));
            }
        }
        if let Some(name) = &options.clock
            && clock.is_none()
        {
            return Err(error(format!(
                "{}: clock {prefix}{name} not found",
                file.display()
            )));
        }
        for name in requested {
            if !bindings.contains_key(name) {
                return Err(error(format!(
                    "{}: signal {prefix}{name} not found",
                    file.display()
                )));
            }
        }
        if bindings.is_empty() {
            return Err(error(format!(
                "{}: no signals under {prefix:?}",
                file.display()
            )));
        }
        let clock = clock.map(|(_, path)| path.clone());
        // A sparse comparison can discard unrelated names before opening the
        // other recording. The reader retains codes to validate every event.
        if options.compare.is_some() && bindings.len() < reader.signals().len() {
            let selected = bindings
                .values()
                .map(|binding| binding.raw.as_str())
                .chain(clock.as_deref())
                .collect::<BTreeSet<_>>();
            reader.retain_signals(|path, _| selected.contains(path));
        }
        Ok(Self {
            source: Source {
                file: file.display().to_string(),
                scope: scope.map(str::to_owned),
                provenance,
                unmapped,
                timescale_fs,
            },
            bindings,
            clock,
            reader,
        })
    }
}

impl Source {
    pub fn error(&self, reason: impl std::fmt::Display) -> Box<syl_span::Diagnostic> {
        error(format!("{}: {reason}", self.file))
    }

    pub fn recording(self, (start, end): (u64, u64)) -> Recording {
        Recording {
            file: self.file,
            scope: self.scope,
            provenance: self.provenance,
            unmapped: self.unmapped,
            timescale_fs: self.timescale_fs.map(|scale| scale.to_string()),
            start: start.to_string(),
            end: end.to_string(),
        }
    }
}
