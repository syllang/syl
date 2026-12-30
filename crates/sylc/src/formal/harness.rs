//! Emit a closed formal environment. Only checked identifiers and integer values
//! enter the wrapper. The SBY script uses fixed local filenames.
use super::plan::{Goal, Mode, Plan};
use std::{collections::BTreeMap, fmt::Write};
use syl_sim::{HwDirection, SimDesign};

/// All names are checked by the plan. Escape only at the final SV token
/// boundary so lookups, stimulus and replay keep the original Syl spelling.
/// A terminating space is required even before punctuation.
pub(super) fn identifier(name: &str) -> String {
    if syl_sv_names::is_reserved(name) {
        format!("\\{name} ")
    } else {
        name.to_owned()
    }
}

pub(super) struct Harness {
    pub sv: String,
    pub origins: BTreeMap<usize, Origin>,
}

pub(super) struct Origin {
    pub kind: &'static str,
    pub path: String,
}

impl Harness {
    /// Flattened DUT sites have a compound source path including the
    /// instantiation line. Only a direct harness location identifies a host property.
    pub fn property(&self, location: &str) -> Option<&Origin> {
        if location.contains('|') {
            return None;
        }
        let (line, _) = location.strip_prefix("harness.sv:")?.split_once('.')?;
        self.origins.get(&line.parse::<usize>().ok()?)
    }
}

impl Plan {
    pub fn harness(&self, design: &SimDesign) -> Harness {
        let env = &self.environment;
        let clock = identifier(&env.clock);
        let mut pins = Vec::new();
        let mut connections = Vec::new();
        let mut wires = String::new();
        for p in design.top_ports() {
            let name = identifier(&p.name);
            let width = design.signal(p.signal).width;
            let wire = format!("wire [{}:0] {name}", width - 1);
            match p.direction {
                HwDirection::Out => writeln!(wires, "  {wire};").unwrap(),
                _ if !env.is_control(&p.name) || p.name == env.clock => {
                    pins.push(format!("input {wire}"))
                }
                _ => {} // Reset has a deterministic local driver.
            }
            connections.push(format!(".{name}({name})"));
        }
        let mut sv = format!(
            "module SylFormalHarness(\n  {}\n);\n{wires}",
            pins.join(",\n  ")
        );
        if let Some(reset) = &env.synchronous_reset {
            let invert = if reset.active_high { "!" } else { "" };
            writeln!(sv, "  reg [31:0] syl$remaining = 32'd{};", reset.cycles).unwrap();
            writeln!(sv, "  wire syl$active = (syl$remaining == 0);").unwrap();
            writeln!(
                sv,
                "  wire {} = {invert}syl$active;",
                identifier(&reset.port)
            )
            .unwrap();
            writeln!(
                sv,
                "  always @(posedge {clock}) if (!syl$active) syl$remaining <= syl$remaining - 1;"
            )
            .unwrap();
        } else {
            writeln!(sv, "  wire syl$active = 1'b1;").unwrap();
        }
        write!(sv, "  {} ", identifier(&self.module)).unwrap();
        if !self.parameters.is_empty() {
            let bindings = self
                .parameters
                .iter()
                .map(|(key, value)| {
                    // As in the SV backend, keep large nat literals positive
                    // when the default Verilog signed width is too narrow.
                    let literal = match (value.as_bool(), value.as_u64()) {
                        (Some(b), _) => format!("1'b{}", u8::from(b)),
                        (_, Some(n)) if n > i32::MAX as u64 => {
                            format!("{}'sd{n}", 65 - n.leading_zeros())
                        }
                        _ => value.to_string(),
                    };
                    format!(".{}({literal})", identifier(key))
                })
                .collect::<Vec<_>>();
            write!(sv, "#({}) ", bindings.join(", ")).unwrap();
        }
        writeln!(sv, "syl$dut (\n    {}\n  );", connections.join(",\n    ")).unwrap();
        for (i, stream) in env.hold_valid_and_payload_after_stall.iter().enumerate() {
            let valid = identifier(&format!("{stream}_valid"));
            let ready = identifier(&format!("{stream}_ready"));
            let payload = identifier(&format!("{stream}_payload"));
            // The flags, unlike an unguarded $past expression, are defined at t=0.
            writeln!(sv, "  reg syl$held{i} = 1'b0;").unwrap();
            writeln!(sv, "  always @(posedge {clock}) begin").unwrap();
            writeln!(sv, "    syl$held{i} <= syl$active && {valid} && !{ready};").unwrap();
            writeln!(sv, "    if (syl$held{i}) begin").unwrap();
            writeln!(sv, "      assume ({valid});").unwrap();
            writeln!(sv, "      assume ({payload} == $past({payload}));").unwrap();
            writeln!(sv, "    end\n  end").unwrap();
        }
        let origins = self
            .properties
            .as_ref()
            .map(|p| p.emit(&mut sv, &clock))
            .unwrap_or_default();
        match &self.goal {
            Some(Goal::OutputHigh { port }) => {
                let port = identifier(port);
                writeln!(
                    sv,
                    "  always @(posedge {clock}) cover (syl$active && {port});"
                )
                .unwrap();
            }
            Some(Goal::StallThenTransfer { stream }) => {
                let valid = identifier(&format!("{stream}_valid"));
                let ready = identifier(&format!("{stream}_ready"));
                writeln!(sv, "  reg syl$stalled = 1'b0;").unwrap();
                writeln!(sv, "  always @(posedge {clock}) begin").unwrap();
                writeln!(sv, "    syl$stalled <= syl$active && {valid} && !{ready};").unwrap();
                writeln!(sv, "    cover (syl$stalled && {valid} && {ready});").unwrap();
                writeln!(sv, "  end").unwrap();
            }
            Some(Goal::Property { .. }) | None => {}
        }
        sv.push_str("endmodule\n");
        Harness { sv, origins }
    }

    pub fn cover_with_assertions(&self) -> bool {
        self.mode == Mode::Cover && !self.assertions.is_empty()
    }

    pub fn script(&self, legacy_sby: bool) -> String {
        // If a tool was unavailable, leave a config which either preserves
        // assertions or fails loudly on an old version.
        let assertion_policy = if self.cover_with_assertions() && !legacy_sby {
            "cover_assert on\n"
        } else {
            ""
        };
        // Count actual cells after parameter binding, hierarchy selection and
        // flattening. No inactive generate or unrelated module may satisfy this
        // check. SMTBMC --presat also checks assumption consistency at each step.
        format!(
            "[options]\nmode {}\n{assertion_policy}depth {}\ntimeout {}\n\n\
             [engines]\nsmtbmc --presat {}\n\n\
             [script]\n\
             logger -werror tri-state\n\
             read_verilog -sv -formal -DFORMAL -DSYNTHESIS design.sv harness.sv\n\
             prep -top SylFormalHarness\nflatten -noscopeinfo -scopename\n\
             check -assert\n\
             async2sync\n\
             chformal -lower\n\
             select -assert-count {} t:$assert\n\
             select -assert-count {} t:$cover\n\
             select -assert-count {} t:$assume\n\n\
             [files]\ndesign.sv\nharness.sv\n",
            self.mode.name(),
            self.solver_depth,
            self.timeout_seconds,
            self.solver.name(),
            self.assertions.len(),
            usize::from(self.goal.is_some()),
            self.assumptions(),
        )
    }
}
