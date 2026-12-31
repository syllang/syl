//! Narrow dynamic part-selects from wide vectors in the two-state word plane.
use super::{B, Builder, Result, View};

impl Builder<'_> {
    /// Select two adjacent words using the high index bits, then shift just
    /// those two. A full-width barrel shifter would move every input word
    /// through all six sub-word stages before discarding most of the result.
    pub(super) fn part_word(&mut self, value: View, base: View, width: u32) -> Result<View> {
        debug_assert!(value.width > 64 && (1..=64).contains(&width));

        // Each leaf covers 64 starting positions. Keep partial words as
        // views so word() masks the tail and respects any nonzero slice low.
        let mut windows = Vec::new();
        let mut previous = value.slice(0, 64);
        for low in (64..value.width).step_by(64) {
            let next = value.limb(low, 64, self.zero);
            windows.push([previous, next]);
            previous = next;
        }
        windows.push([previous, self.zero]);

        // Reduce pairs from the low end of the word index upward. An odd
        // final window is selected only for in-range indices or discarded
        // by the full-width comparison below.
        let mut bit = 6;
        while windows.len() > 1 && bit < base.width {
            let cond = base.slice(bit, 1);
            let mut reduced = Vec::with_capacity(windows.len().div_ceil(2));
            for pair in windows.chunks(2) {
                let mut w = pair[0];
                if let Some(other) = pair.get(1) {
                    w[0] = self.mux(cond, other[0], w[0], 64)?;
                    w[1] = self.mux(cond, other[1], w[1], 64)?;
                }
                reduced.push(w);
            }
            windows = reduced;
            bit += 1;
        }
        let [lo, hi] = windows[0];
        let offset = base.slice(0, base.width.min(6));
        let lower = self.binary(B::Shr, lo, offset, 64)?;
        // The existing checked shift returns zero at 64, including when
        // offset is zero. Seven bits keep the distance 64 representable.
        let word_bits = self.const_word(64, 7);
        let distance = self.binary(B::Sub, word_bits, offset, 7)?;
        let upper = self.binary(B::Shl, hi, distance, 64)?;
        let combined = self.binary(B::BitOr, lower, upper, 64)?;
        let limit = self.const_word(value.width.into(), 32);
        let outside = self.binary(B::GtEq, base, limit, 1)?;
        self.mux(outside, self.zero, combined, width)
    }
}

#[cfg(all(test, feature = "fast-truncated-shr"))]
mod tests;
