//! One short VCD token can represent a million unknown bits. Bound logical
//! expansion independently of the file size and number of timestamps.
use super::Result;
use crate::cli_error;

pub(super) const DEFAULT_VALUE_BYTES: u64 = 64 * 1024 * 1024;

pub(super) struct Budget {
    limit: u64,
    remaining: u64,
}

impl Budget {
    pub fn new(limit: u64) -> Self {
        Self {
            limit,
            remaining: limit,
        }
    }

    fn charge(&mut self, bytes: u64, activity: &str, hint: &str) -> Result<()> {
        self.remaining = self.remaining.checked_sub(bytes).ok_or_else(|| {
            cli_error(
                "E_TRACE_LIMIT",
                format!(
                    "{activity} exceed the {}-byte expanded value budget. {hint}. Increase the budget with --max-value-bytes if needed",
                    self.limit,
                ),
            )
        })?;
        Ok(())
    }

    /// One ASCII byte per bit in every reported value. Reserve both timelines
    /// independently, including aliases, before selecting any changes.
    pub fn signal(&mut self, width: u32) -> Result<()> {
        self.charge(
            u64::from(width),
            "Selected signal values",
            "Narrow the selection with --signal or --scope",
        )
    }

    /// Charge one compact JSON row per alias, including the quoted decimal
    /// timestamp. This also bounds single-bit histories with many changes.
    pub fn change(&mut self, width: u32, tick: u64, aliases: u64) -> Result<()> {
        const FIELDS: u64 = r#"{"time":"","value":""},"#.len() as u64;
        let digits = u64::from(tick.checked_ilog10().unwrap_or_default()) + 1;
        let row = u64::from(width) + digits + FIELDS;
        self.charge(
            row.saturating_mul(aliases),
            "Selected change entries",
            "Choose fewer --signal paths or an earlier --at",
        )
    }

    /// A packed Value has data and unknown planes over 64-bit words. An
    /// overwritten history slot is reused and never charged twice.
    pub fn history(&mut self, width: u32) -> Result<()> {
        self.comparison(u64::from(width).div_ceil(64) * 16)
    }

    pub fn comparison(&mut self, bytes: u64) -> Result<()> {
        self.charge(
            bytes,
            "Comparison values",
            "Choose fewer --signal paths or reduce --context",
        )
    }
}
