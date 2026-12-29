/// Whether a register reset is sampled or asynchronous.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum HwResetMode {
    #[default]
    Sync,
    Async,
}

/// Logic level that asserts a hardware reset.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum HwResetPolarity {
    #[default]
    ActiveHigh,
    ActiveLow,
}

/// Domain annotation on a physical module port before instance connections are resolved.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum HwPortDomain {
    Data,
    Clock {
        name: Option<String>,
    },
    Reset {
        name: Option<String>,
        mode: HwResetMode,
        polarity: HwResetPolarity,
    },
}

impl HwPortDomain {
    /// Declared domain name, if any. A name does not imply a physical clock constraint.
    pub fn name(&self) -> Option<&str> {
        match self {
            Self::Clock { name } | Self::Reset { name, .. } => name.as_deref(),
            Self::Data => None,
        }
    }

    /// True for a clock port, including clocks with an anonymous domain.
    pub fn is_clock(&self) -> bool {
        matches!(self, Self::Clock { .. })
    }

    /// True for a reset port, including resets with an anonymous domain.
    pub fn is_reset(&self) -> bool {
        matches!(self, Self::Reset { .. })
    }

    /// Reset sampling and assertion level, present only for reset ports.
    pub fn reset(&self) -> Option<(HwResetMode, HwResetPolarity)> {
        match self {
            Self::Reset { mode, polarity, .. } => Some((*mode, *polarity)),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests;
