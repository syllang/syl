//! Hash the same bytes we parse. Keep only the previous settled values and
//! the pending rise, regardless of the number of recorded events.
use super::super::{
    Budget, Input, Links, Result, TraceArgs, error,
    input::{Binding, Source},
    report::Recording,
};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::File,
    io::{self, BufReader, Read},
    path::Path,
};
use syl_sim::{
    Value,
    vcd::{VcdId, VcdStream, VcdTick},
};

pub(super) struct Reader<'a> {
    file: File,
    digest: &'a mut Sha256,
}

impl<'a> Reader<'a> {
    pub fn open(path: &Path, digest: &'a mut Sha256) -> Result<Self> {
        let file = File::open(path).map_err(|e| error(format!("{}: {e}", path.display())))?;
        Ok(Self { file, digest })
    }
}

impl Read for Reader<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.file.read(buf)?;
        self.digest.update(&buf[..n]);
        Ok(n)
    }
}

pub(super) struct Side<'a> {
    stream: VcdStream<BufReader<Reader<'a>>>,
    source: Source,
    bindings: BTreeMap<String, Binding>,
    clock: VcdId,
    values: BTreeMap<VcdId, Value>,
    interval: Option<(u64, u64)>,
}

impl<'a> Side<'a> {
    pub fn open(
        (file, scope): (&Path, Option<&str>),
        digest: &'a mut Sha256,
        options: &TraceArgs,
        links: &Links<'_>,
        budget: &mut Budget,
    ) -> Result<Self> {
        let file_reader = Reader::open(file, digest)?;
        let Input {
            source,
            reader,
            bindings,
            clock,
        } = Input::from_reader(file, file_reader, scope, options, Some(links))?;
        let clock = clock.ok_or_else(|| error("evidence requires a clock"))?;
        for binding in bindings.values() {
            budget.signal(binding.signal.width)?;
        }
        Ok(Self {
            clock: reader.signals()[&clock].id,
            stream: reader.select(|_, _| true),
            source,
            bindings,
            values: BTreeMap::new(),
            interval: None,
        })
    }

    pub fn value(&self, path: &str) -> Result<&Value> {
        self.values
            .get(&self.bindings[path].signal.id)
            .ok_or_else(|| {
                self.source
                    .error(format!("{path} has no sample at tick {}", self.time()))
            })
    }

    pub fn raw(&self, path: &str) -> &str {
        &self.bindings[path].raw
    }

    pub fn width(&self, path: &str) -> u32 {
        self.bindings[path].signal.width
    }

    pub fn time(&self) -> u64 {
        self.interval.expect("sampled before a known rising edge").1
    }

    pub fn apply(&mut self, tick: VcdTick) {
        self.interval.get_or_insert((tick.time, tick.time)).1 = tick.time;
        self.values.extend(tick.updates);
    }

    /// Keep the previous settled sample intact until the caller applies the edge.
    fn next_edge(&mut self, rising: bool) -> Result<Option<VcdTick>> {
        while let Some(tick) = self.stream.next_tick().map_err(|e| self.source.error(e))? {
            let previous = self.values.get(&self.clock);
            let clock = tick.updates.get(&self.clock).or(previous);
            match clock.and_then(Value::as_u64) {
                Some(1) if previous.is_none() => {
                    return Err(self.source.error("recording must start with the clock low"));
                }
                Some(level)
                    if level == u64::from(rising)
                        && previous.and_then(Value::as_u64) == Some(u64::from(!rising)) =>
                {
                    return Ok(Some(tick));
                }
                Some(0 | 1) => self.apply(tick),
                _ => {
                    return Err(self
                        .source
                        .error(format!("unknown clock at tick {}", tick.time)));
                }
            }
        }
        Ok(None)
    }

    pub fn rise(&mut self, cycle: u64) -> Result<VcdTick> {
        self.next_edge(true)?
            .ok_or_else(|| self.source.error(format!("missing rising edge {cycle}")))
    }

    pub fn final_fall(&mut self) -> Result<()> {
        let tick = self.next_edge(false)?.ok_or_else(|| {
            self.source
                .error("missing falling edge for the final expectation")
        })?;
        self.apply(tick);
        Ok(())
    }

    pub fn finish(mut self) -> Result<Recording> {
        if self.next_edge(true)?.is_some() {
            return Err(self
                .source
                .error("extra rising edge beyond the replayed prefix"));
        }
        let range = self
            .interval
            .ok_or_else(|| self.source.error("empty VCD"))?;
        Ok(self.source.recording(range))
    }
}
