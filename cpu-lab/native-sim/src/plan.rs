//! Parse once before elaboration. Keep instrumentation independent of the
//! selected optimizations so a profiled baseline still has an empty opt list.
use crate::Result;
use syl_sim::JitStepOptions;

pub struct Plan {
    pub options: JitStepOptions,
    pub flags: Vec<String>,
    pub request_plan: &'static str,
}

impl Plan {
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
