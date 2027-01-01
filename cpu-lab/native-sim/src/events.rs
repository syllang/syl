//! Identical ordered u64 words feed both modes. Only the detail path encodes
//! little-endian bytes for SHA-256, bounded replay and the sparse event log.
use crate::Result;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{BufWriter, Write},
    ops::Range,
};

#[derive(Serialize, PartialEq, Debug)]
pub struct First {
    pub cycle: u64,
    pub pc: u64,
    pub insn: u64,
}

#[derive(Default, Serialize, PartialEq, Debug)]
pub struct Counts {
    pub retired: u64,
    pub traps: u64,
    pub bus: u64,
    pub writes: u64,
    pub checksum: u64,
    pub first_retire: [Option<First>; 4],
}

#[derive(Default)]
pub struct Events {
    pub counts: Counts,
    detail: Option<Box<Detail>>,
}

type Log = BufWriter<File>;

struct Detail {
    range: Range<u64>,
    start: u64,
    hash: Sha256,
    chunks: Log,
    events: Log,
    traps: Log,
    raw: Log,
}

const BLOCK: u64 = 65536;

impl Events {
    pub fn detail(out: &std::path::Path, range: Range<u64>) -> Result<Self> {
        let open = |name: &str| File::create(out.join(name)).map(BufWriter::new);
        Ok(Self {
            counts: Counts::default(),
            detail: Some(Box::new(Detail {
                range,
                start: 0,
                hash: Sha256::new(),
                chunks: open("chunks.txt")?,
                events: open("events.bin")?,
                traps: open("traps.bin")?,
                raw: open("raw.bin")?,
            })),
        })
    }

    #[inline(always)]
    pub fn event_mode<const DETAIL: bool, const N: usize>(
        &mut self,
        words: [u64; N],
        save: bool,
    ) -> std::io::Result<()> {
        let mut h = self.counts.checksum;
        for word in words {
            h = h.rotate_left(7) ^ word;
        }
        self.counts.checksum = h.wrapping_mul(0x9e37_79b9_7f4a_7c15);
        if DETAIL && let Some(d) = self.detail.as_mut() {
            d.record(words, save)?;
        }
        Ok(())
    }

    #[allow(dead_code)]
    #[inline]
    pub fn event<const N: usize>(&mut self, words: [u64; N], save: bool) -> std::io::Result<()> {
        self.event_mode::<true, N>(words, save)
    }

    pub fn finish(self, cycles: u64) -> Result<Counts> {
        if let Some(mut d) = self.detail {
            while d.start < cycles {
                d.chunk(cycles.min(d.start + BLOCK))?;
            }
            for mut file in [d.chunks, d.events, d.traps, d.raw] {
                file.flush()?;
            }
        }
        Ok(self.counts)
    }
}

impl Detail {
    #[inline(never)]
    fn record<const N: usize>(&mut self, words: [u64; N], save: bool) -> std::io::Result<()> {
        let cycle = words[0];
        while cycle >= self.start + BLOCK {
            self.chunk(self.start + BLOCK)?;
        }
        let bytes = words.map(u64::to_le_bytes);
        let bytes = bytes.as_flattened();
        self.hash.update(bytes);
        if save {
            self.events.write_all(bytes)?;
        }
        if words[1] == 3 {
            self.traps.write_all(bytes)?;
        }
        if self.range.contains(&cycle) {
            self.raw.write_all(bytes)?;
        }
        Ok(())
    }

    fn chunk(&mut self, end: u64) -> std::io::Result<()> {
        let digest = self.hash.finalize_reset();
        writeln!(self.chunks, "{} {end} {digest:x}", self.start)?;
        self.start = end;
        Ok(())
    }
}

#[cfg(test)]
#[path = "events_test.rs"]
mod tests;
