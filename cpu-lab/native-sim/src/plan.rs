//! Parse once before elaboration. Keep instrumentation independent of the
//! selected optimizations so a profiled baseline still has an empty opt list.
use crate::Result;
use syl_sim::JitStepOptions;

pub struct Plan {
    pub options: JitStepOptions,
    pub flags: Vec<String>,
    pub request_plan: &'static str,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BatchMode {
    Auto,
    V1,
    Off,
}

impl Plan {
    pub fn parse_batch(
        &self,
        mode_raw: &str,
        cap_raw: &str,
        phase: &str,
        bytewise: bool,
        profile: bool,
        has_aot_cache: bool,
    ) -> Result<(bool, u64)> {
        let mode = match mode_raw {
            "" => BatchMode::Auto,
            "v1" => BatchMode::V1,
            "off" => BatchMode::Off,
            _ => return Err(format!("invalid SYL_BOARD_BATCH {mode_raw:?}").into()),
        };
        let cap = if cap_raw.is_empty() {
            65536
        } else {
            let v: u64 = cap_raw
                .parse()
                .map_err(|_| format!("invalid SYL_BOARD_BATCH_CAP {cap_raw:?}"))?;
            if !(1..=65536).contains(&v) {
                return Err(format!("SYL_BOARD_BATCH_CAP out of range 1..=65536: {v}").into());
            }
            v
        };
        let aot_supported = cfg!(all(
            feature = "aot",
            target_os = "linux",
            target_pointer_width = "64"
        ));
        let eligible = aot_supported
            && has_aot_cache
            && phase == "full"
            && !bytewise
            && !profile
            && self.flags.is_empty();
        let enabled = match mode {
            BatchMode::Off => false,
            BatchMode::Auto => eligible,
            BatchMode::V1 => {
                if !aot_supported {
                    return Err("SYL_BOARD_BATCH=v1 requires 64-bit Linux build with feature aot".into());
                }
                if !has_aot_cache {
                    return Err("SYL_BOARD_BATCH=v1 requires SYL_BOARD_AOT_DIR".into());
                }
                if phase != "full" {
                    return Err("SYL_BOARD_BATCH=v1 requires phase full".into());
                }
                if bytewise {
                    return Err("SYL_BOARD_BATCH=v1 requires direct device mode".into());
                }
                if profile {
                    return Err("SYL_BOARD_BATCH=v1 requires SYL_BOARD_PROFILE=0".into());
                }
                if !self.flags.is_empty() {
                    return Err("SYL_BOARD_BATCH=v1 requires empty SYL_BOARD_OPT".into());
                }
                true
            }
        };
        Ok((enabled, cap))
    }

    pub fn parse(phase: &str, flags: &str, profile: bool) -> Result<Self> {
        let mut options = JitStepOptions {
            count_arithmetic: profile,
            ..Default::default()
        };
        let mut selected = Vec::new();
        if !flags.is_empty() {
            for name in flags.split(',') {
                let flag = match name {
                    "reuse" => &mut options.reuse,
                    "pending" => &mut options.pending,
                    "sparse" => &mut options.sparse,
                    "bits" => &mut options.bits,
                    "lazy" => &mut options.lazy,
                    "dedup" => &mut options.dedup,
                    "writeback" => &mut options.writeback,
                    _ => return Err(format!("unknown SYL_BOARD_OPT flag {name:?}").into()),
                };
                if *flag {
                    return Err(format!("duplicate SYL_BOARD_OPT flag {name}").into());
                }
                *flag = true;
                selected.push(name.to_owned());
            }
        }
        if options.bits && !options.sparse {
            return Err("bits requires sparse".into());
        }
        if options.reuse && (phase != "requests" || options.sparse) {
            return Err("reuse requires requests without sparse".into());
        }
        if options.pending && (phase != "requests" || !options.sparse) {
            return Err("pending requires requests with sparse".into());
        }
        options.count_pending = profile && options.pending;
        let request_plan = match phase {
            "full" => "full",
            "requests" if options.reuse => "reuse",
            "requests" if options.pending => "pending",
            "requests" if options.sparse => "sparse-shared",
            "requests" => "static",
            _ => return Err(format!("unknown phase {phase}").into()),
        };
        Ok(Self {
            options,
            flags: selected,
            request_plan,
        })
    }
}

#[cfg(test)]
#[path = "plan_test.rs"]
mod tests;
