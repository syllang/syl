//! Resolve each logical pair against its own header. A code or identifier
//! from one VCD must never be interpreted in the other reader's namespace.
use super::{Budget, Error, Options, Pair, VcdId, VcdReader};
use crate::{
    Value,
    vcd::{VcdSignal, VcdStream, VcdTick, tokens::invalid},
};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    io::{self, BufRead},
};

type Result<T> = std::result::Result<T, Error>;

pub(super) fn pairs(
    left: &BTreeMap<String, VcdSignal>,
    right: &BTreeMap<String, VcdSignal>,
    options: &Options<'_>,
    budget: &mut Budget,
) -> Result<Vec<Pair>> {
    let mut pairs = Vec::new();
    let mut add = |path: &str, a: &str, b: &str| -> Result<()> {
        let a = left
            .get(a)
            .ok_or_else(|| Error::Left(invalid(format!("signal {a} not found"))))?;
        let b = right
            .get(b)
            .ok_or_else(|| Error::Right(invalid(format!("signal {b} not found"))))?;
        if a.width != b.width {
            return Err(Error::Invalid(format!(
                "{path} has different widths ({} and {})",
                a.width, b.width
            )));
        }
        if let (Some(range), Some(other)) = (a.range, b.range)
            && range != other
        {
            return Err(Error::Invalid(format!(
                "{path} has different packed ranges"
            )));
        }
        // Reserve the two output values, even for aliases, before reading
        // any changes. One short VCD token can represent a million bits.
        budget.signals(2 * u64::from(a.width))?;
        pairs.push(Pair {
            path: path.to_owned(),
            left: a.id,
            right: b.id,
        });
        Ok(())
    };
    if options.signals.is_empty() {
        for name in left.keys() {
            add(name, name, name)?;
        }
        if let Some(path) = right.keys().find(|path| !left.contains_key(*path)) {
            return Err(Error::Left(invalid(format!("signal {path} not found"))));
        }
    } else {
        for signal in options.signals {
            add(signal.path, signal.left, signal.right)?;
        }
        pairs.sort_unstable_by(|a, b| a.path.cmp(&b.path));
        for pair in pairs.windows(2) {
            if pair[0].path == pair[1].path {
                return Err(Error::Invalid(format!(
                    "duplicate signal path {}",
                    pair[0].path
                )));
            }
        }
    }
    if pairs.is_empty() {
        return Err(Error::Invalid("no signals to compare".into()));
    }
    Ok(pairs)
}

/// One timestamp of lookahead, one current value per selected code and a
/// bounded history of samples. Logical aliases index the same code.
pub(super) struct Side<R> {
    stream: VcdStream<R>,
    pending: Option<VcdTick>,
    clock: Option<VcdId>,
    error: fn(io::Error) -> Error,
    aliases: BTreeMap<VcdId, Vec<usize>>,
    values: BTreeMap<VcdId, Value>,
    changed: BTreeSet<VcdId>,
    recent: BTreeMap<VcdId, VecDeque<(u128, Value)>>,
    pub start: u64,
    pub end: u64,
}

impl<R: BufRead> Side<R> {
    pub fn new(
        reader: VcdReader<R>,
        ids: impl Iterator<Item = VcdId>,
        clock: Option<&str>,
        error: fn(io::Error) -> Error,
    ) -> Result<Self> {
        let clock = clock
            .map(|path| {
                let signal = reader
                    .signals()
                    .get(path)
                    .ok_or_else(|| error(invalid(format!("clock {path} not found"))))?;
                if signal.width != 1 {
                    return Err(error(invalid(format!("clock {path} is not one bit"))));
                }
                Ok(signal.id)
            })
            .transpose()?;
        let mut aliases = BTreeMap::<VcdId, Vec<usize>>::new();
        for (index, id) in ids.enumerate() {
            aliases.entry(id).or_default().push(index);
        }
        let mut stream = reader.select(|_, s| Some(s.id) == clock || aliases.contains_key(&s.id));
        let first = stream
            .next_tick()
            .map_err(error)?
            .ok_or_else(|| error(invalid("no VCD timestamps or values")))?;
        let start = first.time;
        Ok(Self {
            stream,
            pending: Some(first),
            clock,
            error,
            aliases,
            values: BTreeMap::new(),
            changed: BTreeSet::new(),
            recent: BTreeMap::new(),
            start,
            end: start,
        })
    }

    pub fn peek(&self) -> Option<u64> {
        self.pending.as_ref().map(|tick| tick.time)
    }

    fn next(&mut self) -> Result<Option<VcdTick>> {
        let Some(tick) = self.pending.take() else {
            return Ok(None);
        };
        self.end = tick.time;
        self.pending = self.stream.next_tick().map_err(self.error)?;
        Ok(Some(tick))
    }

    pub fn finish_time(&mut self) -> Result<()> {
        while self.next()?.is_some() {}
        Ok(())
    }

    pub fn advance(&mut self) -> Result<()> {
        let tick = self.next()?.expect("peeked timestamp");
        for (id, value) in tick.updates {
            if self.values.get(&id) != Some(&value) {
                self.changed.insert(id);
                self.values.insert(id, value);
            }
        }
        Ok(())
    }

    pub fn next_edge(&mut self, rising: bool) -> Result<bool> {
        let clock = self.clock.expect("validated clock");
        let desired = u64::from(rising);
        while self.peek().is_some() {
            let previous = self.values.get(&clock).and_then(Value::as_u64);
            self.advance()?;
            let Some(value) = self.values.get(&clock) else {
                continue;
            };
            let level = value.as_u64().ok_or_else(|| {
                (self.error)(invalid(format!("clock is {value} at tick {}", self.end)))
            })?;
            if previous == Some(1 - desired) && level == desired {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub fn tail_edges(&mut self, rising: bool, found: bool) -> Result<u128> {
        let mut count = u128::from(found);
        while self.next_edge(rising)? {
            count += 1;
        }
        Ok(count)
    }

    pub fn require_initial(&self, id: VcdId, path: &str) -> Result<()> {
        if !self.values.contains_key(&id) {
            return Err((self.error)(invalid(format!(
                "no recorded value for {path} at the first sample"
            ))));
        }
        Ok(())
    }

    pub fn changed_pairs(&self) -> impl Iterator<Item = usize> + '_ {
        self.changed
            .iter()
            .filter_map(|id| self.aliases.get(id))
            .flatten()
            .copied()
    }

    pub fn current(&self, id: VcdId) -> &Value {
        &self.values[&id]
    }

    // N changes per code cover the last N samples, even across sparse changes
    // and multiple intervening assignments between clock edges.
    pub fn remember(&mut self, sample: u128, limit: usize, budget: &mut Budget) -> Result<()> {
        for id in std::mem::take(&mut self.changed) {
            let changes = self.recent.entry(id).or_default();
            if changes.len() == limit {
                changes.pop_front();
            } else {
                // Two planes per 64-bit word. Reuse a reserved slot on overwrite.
                budget.comparison(u64::from(self.values[&id].width()).div_ceil(64) * 16)?;
            }
            changes.push_back((sample, self.values[&id].clone()));
        }
        Ok(())
    }

    pub fn at(&self, id: VcdId, sample: u128) -> &Value {
        self.recent[&id]
            .iter()
            .rev()
            .find(|(time, _)| *time <= sample)
            .map(|(_, value)| value)
            .expect("sample in retained history")
    }

    pub fn into_values(mut self) -> BTreeMap<VcdId, Value> {
        // Reuse the live value table for the sampled answers. An alias never
        // requires an extra packed copy, even after a long unmatched tail.
        for (id, mut history) in self.recent {
            if let Some((_, value)) = history.pop_back() {
                self.values.insert(id, value);
            }
        }
        self.values
    }
}
