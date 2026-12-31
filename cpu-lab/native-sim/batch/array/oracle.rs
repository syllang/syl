//! Handwritten ready/valid contract for sixteen one-entry fall-through buffers.
use super::{CHANNELS, OUTPUT_WORDS, PACKED};

pub struct Input {
    pub reset: bool,
    pub tags: [u64; 2],
    pub payload: [u64; PACKED],
    pub valid: u64,
    pub ready: u64,
    pub key: u64,
}

impl Input {
    pub fn values(&self) -> [&[u64]; 6] {
        const RESET: [u64; 2] = [0, 1];
        [
            &RESET[usize::from(self.reset)..=usize::from(self.reset)],
            &self.tags,
            &self.payload,
            std::slice::from_ref(&self.valid),
            std::slice::from_ref(&self.ready),
            std::slice::from_ref(&self.key),
        ]
    }
}

const WORD_MASK: u64 = (1 << 41) - 1;

fn field(words: &[u64], start: usize) -> u64 {
    let offset = start % 64;
    let index = start / 64;
    let lo = words[index] >> offset;
    let hi = if offset > 64 - 41 {
        words[index + 1] << (64 - offset)
    } else {
        0
    };
    (lo | hi) & WORD_MASK
}

fn append(words: &mut [u64], start: usize, value: u64) {
    let offset = start % 64;
    let index = start / 64;
    words[index] |= value << offset;
    if offset > 64 - 41 {
        words[index + 1] |= value >> (64 - offset);
    }
}

#[derive(Clone, Default)]
pub struct LaneArray {
    held: [Option<u64>; CHANNELS],
}

impl LaneArray {
    pub fn edge(&mut self, input: &Input, marker: bool) -> [u64; OUTPUT_WORDS] {
        let mut result = [0; OUTPUT_WORDS];
        for (lane, slot) in self.held.iter_mut().enumerate() {
            let incoming = field(&input.payload, lane * 41);
            let valid = input.valid >> lane & 1 != 0;
            let ready = input.ready >> lane & 1 != 0;
            // Simultaneous drain/fill replaces a full slot. An empty ready
            // slot passes straight through and does not capture.
            if input.reset {
                *slot = None;
            } else {
                *slot = match (*slot, valid, ready) {
                    (Some(_), true, true) | (None, true, false) => Some(incoming),
                    (Some(_), false, true) => None,
                    (held, _, _) => held,
                };
            }
            let visible = slot.unwrap_or(incoming);
            let tag = input.tags[lane / 8] >> ((lane % 8) * 8) & 255;
            let incremented = (visible >> 9) as u32;
            let tagged = (u64::from(incremented.wrapping_add(1)) << 9) | (tag << 1) | (visible & 1);
            append(&mut result[..PACKED], lane * 41, tagged);
            result[PACKED] |= u64::from(slot.is_some() || valid) << lane;
            result[PACKED + 1] |= u64::from(slot.is_none() || ready) << lane;
        }
        result[PACKED + 2] = u64::from(marker);
        result
    }
}
