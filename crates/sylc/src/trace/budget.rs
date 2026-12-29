//! Limit expanded query values independently of recording length.
use super::Result;
use crate::cli_error;

pub(super) enum Limit {
    Signals,
    Changes,
    Comparison,
}

impl Limit {
    pub fn error(self, limit: u64) -> Box<syl_span::Diagnostic> {
        let (activity, hint) = match self {
            Self::Signals => (
                "Selected signal values",
                "Narrow the selection with --signal or --scope",
            ),
            Self::Changes => (
                "Selected change entries",
                "Choose fewer --signal paths or an earlier --at",
            ),
            Self::Comparison => (
                "Comparison values",
                "Choose fewer --signal paths or reduce --context",
            ),
        };
        cli_error(
            "E_TRACE_LIMIT",
            format!(
                "{activity} exceed the {limit}-byte expanded value budget. {hint}. Increase the budget with --max-value-bytes if needed"
            ),
        )
    }
}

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

    fn charge(&mut self, bytes: u64, activity: Limit) -> Result<()> {
        self.remaining = self
            .remaining
            .checked_sub(bytes)
            .ok_or_else(|| activity.error(self.limit))?;
        Ok(())
    }

    /// One ASCII byte per bit in every reported value, including aliases.
    pub fn signal(&mut self, width: u32) -> Result<()> {
        self.charge(u64::from(width), Limit::Signals)
    }

    /// Charge one compact JSON row per alias, including the quoted decimal
    /// timestamp. This also bounds single-bit histories with many changes.
    pub fn change(&mut self, width: u32, tick: u64, aliases: u64) -> Result<()> {
        const FIELDS: u64 = r#"{"time":"","value":""},"#.len() as u64;
        let digits = u64::from(tick.checked_ilog10().unwrap_or_default()) + 1;
        let row = u64::from(width) + digits + FIELDS;
        self.charge(row.saturating_mul(aliases), Limit::Changes)
    }
}
