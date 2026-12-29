//! Count mapped primitive instances. Packing, routing and device utilization are different measurements.
use super::{Result, report};
use clap::ValueEnum;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, Eq, PartialEq, ValueEnum, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Target {
    Generic,
    Xc7,
    Ecp5,
    Ice40,
}

impl Target {
    pub fn name(self) -> &'static str {
        match self {
            Self::Generic => "generic",
            Self::Xc7 => "xc7",
            Self::Ecp5 => "ecp5",
            Self::Ice40 => "ice40",
        }
    }
}

#[derive(Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Resources<T = u64> {
    pub lut: T,
    pub ff: T,
    pub bram: Option<T>,
    pub dsp: Option<T>,
}

impl Resources {
    pub fn difference(&self, prior: &Self) -> Resources<i128> {
        let difference = |(n, p)| i128::from(n) - i128::from(p);
        Resources {
            lut: difference((self.lut, prior.lut)),
            ff: difference((self.ff, prior.ff)),
            bram: self.bram.zip(prior.bram).map(difference),
            dsp: self.dsp.zip(prior.dsp).map(difference),
        }
    }

    pub fn count(target: Target, cells: &BTreeMap<String, u64>) -> Result<Self> {
        let mut counts = Self {
            lut: 0,
            ff: 0,
            bram: (target != Target::Generic).then_some(0),
            dsp: (target != Target::Generic).then_some(0),
        };
        for (name, &n) in cells {
            let counter = match (target, name.as_str()) {
                (Target::Generic, "$lut")
                | (Target::Xc7, "LUT1" | "LUT2" | "LUT3" | "LUT4" | "LUT5" | "LUT6" | "LUT6_2")
                | (Target::Ecp5, "LUT4")
                | (Target::Ice40, "SB_LUT4") => &mut counts.lut,

                (Target::Generic, kind)
                    if kind.starts_with("$_DFF") || kind.starts_with("$_SDFF") =>
                {
                    &mut counts.ff
                }
                (Target::Ice40, kind) if kind.starts_with("SB_DFF") => &mut counts.ff,
                (Target::Ecp5, "TRELLIS_FF") => &mut counts.ff,
                (Target::Xc7, kind)
                    if matches!(
                        kind.strip_suffix("_1").unwrap_or(kind),
                        "FD" | "FDC" | "FDE" | "FDP" | "FDCE" | "FDPE" | "FDRE" | "FDSE"
                    ) =>
                {
                    &mut counts.ff
                }

                (Target::Xc7, "RAMB18E1" | "RAMB36E1")
                | (Target::Ecp5, "DP16KD" | "PDPW16KD")
                | (
                    Target::Ice40,
                    "SB_RAM40_4K" | "SB_RAM40_4KNR" | "SB_RAM40_4KNW" | "SB_RAM40_4KNRNW",
                ) => counts.bram.get_or_insert(0),

                (Target::Xc7, "DSP48E1")
                | (Target::Ecp5, "MULT18X18D")
                | (Target::Ice40, "SB_MAC16") => counts.dsp.get_or_insert(0),
                // The unmodified cell histogram also includes carry, I/O, distributed RAM,
                // clocking and Yosys metadata cells. Never guess their packing cost.
                _ => continue,
            };
            *counter = counter
                .checked_add(n)
                .ok_or_else(|| report::error("mapped resource count overflow"))?;
        }
        Ok(counts)
    }
}
