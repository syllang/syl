use super::{Budget, Links, Result, TraceArgs, error, provenance::Provenance, report::Recording};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io::BufReader,
    path::{Path, PathBuf},
};
use syl_sim::vcd::{VcdId, VcdReader, VcdSignal, VcdStream, VcdTick};

pub(super) struct Binding {
    pub raw: String,
    pub signal: VcdSignal,
}

/// Keep a single timestamp of lookahead, including empty timestamps at the
/// start or end of a run. Values are never expanded for unrelated identifiers.
pub(super) struct Input {
    file: PathBuf,
    scope: Option<String>,
    provenance: Provenance,
    unmapped: usize,
    stream: VcdStream<BufReader<File>>,
    pending: Option<VcdTick>,
    pub bindings: BTreeMap<String, Binding>,
    pub timescale_fs: Option<u64>,
    pub clock: Option<VcdId>,
    pub start: u64,
    pub end: u64,
}

impl Input {
    pub fn open(
        file: &Path,
        scope: Option<&str>,
        options: &TraceArgs,
        links: Option<&Links<'_>>,
        budget: &mut Budget,
    ) -> Result<Self> {
        let fail = |err| error(format!("{}: {err}", file.display()));
        let reader =
            VcdReader::new(BufReader::new(File::open(file).map_err(fail)?)).map_err(fail)?;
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
        let mut ids = BTreeSet::new();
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
                if clock.is_some_and(|id| id != signal.id) {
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
                clock = Some(signal.id);
                ids.insert(signal.id);
            }
            if !requested.is_empty() && !requested.contains(path) {
                continue;
            }
            ids.insert(signal.id);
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
        for binding in bindings.values() {
            budget.signal(binding.signal.width)?;
        }
        let mut stream = reader.select(|_, signal| ids.contains(&signal.id));
        let first = stream
            .next_tick()
            .map_err(fail)?
            .ok_or_else(|| error(format!("{}: no VCD timestamps or values", file.display())))?;
        let start = first.time;
        Ok(Self {
            file: file.to_owned(),
            scope: scope.map(str::to_owned),
            bindings,
            provenance,
            unmapped,
            clock,
            timescale_fs,
            stream,
            pending: Some(first),
            start,
            end: start,
        })
    }

    pub fn peek(&self) -> Option<u64> {
        self.pending.as_ref().map(|tick| tick.time)
    }

    pub fn next(&mut self) -> Result<Option<VcdTick>> {
        let Some(tick) = self.pending.take() else {
            return Ok(None);
        };
        self.end = tick.time;
        self.pending = self
            .stream
            .next_tick()
            .map_err(|err| error(format!("{}: {err}", self.file.display())))?;
        Ok(Some(tick))
    }

    pub fn metadata(&self) -> Recording {
        Recording {
            file: self.file.display().to_string(),
            scope: self.scope.clone(),
            provenance: self.provenance.clone(),
            unmapped: self.unmapped,
            timescale_fs: self.timescale_fs.map(|scale| scale.to_string()),
            start: self.start.to_string(),
            end: self.end.to_string(),
        }
    }
}
