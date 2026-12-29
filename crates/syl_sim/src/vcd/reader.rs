use super::{
    header::{Header, Net},
    tokens::{Tokens, invalid},
};
use crate::Value;
// Nested imports make rustdoc 1.101 report VcdTick::updates as std::BTreeMap.
use std::collections::{BTreeMap, HashMap};
use std::io::{self, BufRead};

/// An identifier in one VCD file. Aliased declarations have the same ID.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct VcdId(pub(super) usize);

/// One declaration. The scope-qualified name is the key in the signal table.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct VcdSignal {
    pub id: VcdId,
    pub width: u32,
    /// Original VCD identifier code, unrelated to the Syl simulation ID.
    pub code: String,
    /// Declared packed range in left-to-right order, when present.
    pub range: Option<(i64, i64)>,
}

/// A settled timestamp, including all writes at repeated copies of that tick.
#[derive(Debug)]
#[non_exhaustive]
pub struct VcdTick {
    pub time: u64,
    /// Last assignment per selected code. Unwritten codes hold their values.
    pub updates: BTreeMap<VcdId, Value>,
}

/// Streaming reader for four-state scalar and binary VCD. Signal widths are
/// limited to 1,048,576 bits. Unsupported variable types and malformed input
/// are errors, including in unselected declarations and changes.
pub struct VcdReader<R> {
    tokens: Tokens<R>,
    header: Header,
}

impl<R: BufRead> VcdReader<R> {
    /// Parse through the end of the declarations, leaving values unread.
    pub fn new(input: R) -> io::Result<Self> {
        let mut tokens = Tokens::new(input);
        let header = Header::parse(&mut tokens).map_err(|e| tokens.locate(e))?;
        Ok(Self { tokens, header })
    }

    /// Retained signal paths in lexical order. A dot separates scope components.
    /// Literal dots and backslashes within a component are backslash-escaped.
    pub fn signals(&self) -> &BTreeMap<String, VcdSignal> {
        &self.header.signals
    }

    /// Release unwanted declaration paths before opening another recording.
    /// Remaining aliases keep their original codes and IDs. Later reads
    /// still validate every value change, even for removed declarations.
    pub fn retain_signals(&mut self, mut include: impl FnMut(&str, &VcdSignal) -> bool) {
        self.header
            .signals
            .retain(|path, signal| include(path, signal));
    }

    /// Femtoseconds per tick, or None if the file did not declare a timescale.
    pub fn timescale_fs(&self) -> Option<u64> {
        self.header.timescale_fs
    }

    /// Optional producer-declared (schema version, SHA-256) source metadata.
    /// Its presence does not establish that a recording matches a design.
    pub fn source_digest(&self) -> Option<(u32, &str)> {
        self.header
            .source_digest
            .as_ref()
            .map(|(version, digest)| (*version, digest.as_str()))
    }

    /// Visit timestamps without retaining the history. Include at least one
    /// alias of a code to receive its updates. Drain the stream to validate EOF.
    pub fn select(mut self, include: impl FnMut(&str, &VcdSignal) -> bool) -> VcdStream<R> {
        self.filter(include);
        self.stream()
    }

    /// Build a sparse index of selected histories, storing aliased values once.
    pub fn index(mut self, include: impl FnMut(&str, &VcdSignal) -> bool) -> io::Result<VcdIndex> {
        self.filter(include);
        let mut index = VcdIndex {
            signals: std::mem::take(&mut self.header.signals),
            timescale_fs: self.header.timescale_fs,
            range: None,
            changes: BTreeMap::new(),
        };
        let mut stream = self.stream();
        while let Some(tick) = stream.next_tick()? {
            index.range.get_or_insert((tick.time, tick.time)).1 = tick.time;
            for (id, value) in tick.updates {
                let changes = index.changes.entry(id).or_default();
                if changes.last().is_none_or(|(_, v)| *v != value) {
                    changes.push((tick.time, value));
                }
            }
        }
        Ok(index)
    }

    fn filter(&mut self, include: impl FnMut(&str, &VcdSignal) -> bool) {
        self.retain_signals(include);
        for signal in self.header.signals.values() {
            self.header.nets.get_mut(&signal.code).unwrap().selected = true;
        }
    }

    fn stream(self) -> VcdStream<R> {
        VcdStream {
            tokens: self.tokens,
            nets: self.header.nets,
            token: Vec::new(),
            code: Vec::new(),
            next_time: None,
            done: false,
            dumping: true,
        }
    }
}

/// Sparse, settled four-state histories for interactive random-access queries.
pub struct VcdIndex {
    signals: BTreeMap<String, VcdSignal>,
    timescale_fs: Option<u64>,
    range: Option<(u64, u64)>,
    changes: BTreeMap<VcdId, Vec<(u64, Value)>>,
}

impl VcdIndex {
    pub fn signals(&self) -> &BTreeMap<String, VcdSignal> {
        &self.signals
    }

    pub fn timescale_fs(&self) -> Option<u64> {
        self.timescale_fs
    }

    /// Inclusive first and last timestamps, counting ticks without changes.
    pub fn range(&self) -> Option<(u64, u64)> {
        self.range
    }

    /// None for absent paths. Present paths can have no recorded values.
    pub fn changes(&self, path: &str) -> Option<&[(u64, Value)]> {
        let id = self.signals.get(path)?.id;
        Some(self.changes.get(&id).map_or(&[], Vec::as_slice))
    }

    /// The last settled value at or before the tick. Returns None before the
    /// first assignment or outside the recorded interval, distinct from X.
    pub fn value_at(&self, path: &str, tick: u64) -> Option<&Value> {
        if tick > self.range?.1 {
            return None;
        }
        let changes = self.changes(path)?;
        let end = changes.partition_point(|(time, _)| *time <= tick);
        Some(&changes[end.checked_sub(1)?].1)
    }
}

/// Selected VCD updates with memory proportional to the declarations and one
/// timestamp of selected values. Unselected bit strings are validated in place.
pub struct VcdStream<R> {
    tokens: Tokens<R>,
    nets: HashMap<String, Net>,
    token: Vec<u8>,
    code: Vec<u8>,
    next_time: Option<u64>,
    done: bool,
    dumping: bool,
}

impl<R: BufRead> VcdStream<R> {
    /// Return the next timestamp. An error terminates the stream.
    pub fn next_tick(&mut self) -> io::Result<Option<VcdTick>> {
        if self.done {
            return Ok(None);
        }
        self.read_tick().map_err(|error| {
            self.done = true;
            self.tokens.locate(error)
        })
    }

    fn read_tick(&mut self) -> io::Result<Option<VcdTick>> {
        let mut updates = BTreeMap::new();
        let mut time = self.next_time.take();
        let mut block = false;
        while let Some(token) = self.tokens.next(&mut self.token)? {
            match token {
                "$comment" => self.tokens.skip(&mut self.token)?,
                "$dumpvars" | "$dumpall" | "$dumpon" | "$dumpoff" if !block => {
                    time.get_or_insert(0);
                    block = true;
                    if token == "$dumpon" {
                        self.dumping = true;
                    } else if token == "$dumpoff" {
                        // Do not hold old values across a gap in the recording,
                        // including dumps that omit the usual explicit X list.
                        self.dumping = false;
                        // Icarus records immutable parameters in the initial
                        // $dumpall only. They remain known during and after a gap.
                        for net in self
                            .nets
                            .values()
                            .filter(|net| net.selected && !net.parameter)
                        {
                            updates.insert(net.id, Value::x(net.width));
                        }
                    }
                }
                "$end" if block => block = false,
                _ if token.starts_with('#') && !block => {
                    let tick = &token[1..];
                    let tick = tick
                        .parse::<u64>()
                        .ok()
                        .filter(|_| !tick.starts_with('+'))
                        .ok_or_else(|| invalid(format!("invalid timestamp {token:?}")))?;
                    let current = *time.get_or_insert(tick);
                    if tick < current {
                        return Err(invalid(format!(
                            "time moved backwards from {current} to {tick}"
                        )));
                    }
                    if tick != current {
                        self.next_time = Some(tick);
                        break;
                    }
                }
                _ => {
                    time.get_or_insert(0);
                    let (bits, code, scalar) = match token.as_bytes()[0] {
                        b'b' | b'B' => (&token[1..], self.tokens.get(&mut self.code)?, false),
                        b'0' | b'1' | b'x' | b'X' | b'z' | b'Z' => (&token[..1], &token[1..], true),
                        _ => return Err(invalid(format!("unexpected value or command {token:?}"))),
                    };
                    let net = self
                        .nets
                        .get(code)
                        .ok_or_else(|| invalid(format!("undeclared identifier code {code:?}")))?;
                    if (scalar && net.width != 1)
                        || bits.is_empty()
                        || bits.len() > net.width as usize
                    {
                        return Err(invalid(format!(
                            "invalid value width for code {code:?} ({} bits)",
                            net.width
                        )));
                    }
                    if !bits
                        .bytes()
                        .all(|b| matches!(b, b'0' | b'1' | b'x' | b'X' | b'z' | b'Z'))
                    {
                        return Err(invalid(format!("invalid binary digit for code {code:?}")));
                    }
                    if !self.dumping && !bits.bytes().all(|b| matches!(b, b'x' | b'X')) {
                        return Err(invalid("non-X assignment while dumping is disabled"));
                    }
                    if net.selected {
                        updates.insert(net.id, decode(bits, net.width)?);
                    }
                }
            }
        }
        if block {
            return Err(invalid("unterminated VCD dump directive"));
        }
        self.done = self.next_time.is_none();
        Ok(time.map(|time| VcdTick { time, updates }))
    }
}

fn decode(bits: &str, width: u32) -> io::Result<Value> {
    let value = bits.parse::<Value>().map_err(invalid)?;
    if value.width() == width {
        return Ok(value);
    }
    // VCD shortens a vector by omitting leading zeros or repeated X / Z.
    let mut expanded = match bits.as_bytes()[0] {
        b'x' | b'X' => Value::x(width),
        b'z' | b'Z' => Value::z(width),
        _ => Value::zero(width),
    };
    expanded.insert(0, &value);
    Ok(expanded)
}
