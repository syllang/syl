//! Resolve all names, widths, roles and domains on the same concrete design as replay.
use super::{Result, args, invalid, properties::Properties};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use syl_emit::EmittedSvBundle;
use syl_sim::{HwDirection, HwResetMode, HwResetPolarity, ParamValue, SignalId, SimDesign};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Mode {
    Prove,
    Bmc,
    Cover,
}

impl Mode {
    pub fn name(self) -> &'static str {
        match self {
            Self::Prove => "prove",
            Self::Bmc => "bmc",
            Self::Cover => "cover",
        }
    }
}

#[derive(Debug, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(super) enum Goal {
    OutputHigh { port: String },
    StallThenTransfer { stream: String },
    Property { name: String },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Reset {
    pub port: String,
    pub active_high: bool,
    pub cycles: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Environment {
    pub clock: String,
    #[serde(deserialize_with = "super::schema::optional")]
    pub synchronous_reset: Option<Reset>,
    /// List only explicitly requested upstream assumptions.
    pub hold_valid_and_payload_after_stall: Vec<String>,
}

impl Environment {
    pub fn resolve(
        design: &SimDesign,
        reset_cycles: Option<u32>,
        streams: &[String],
    ) -> Result<Self> {
        if !design.externs.is_empty() {
            return Err(invalid("formal does not support external cells"));
        }
        if design
            .instances
            .iter()
            .flat_map(|i| &i.ports)
            .any(|p| p.direction == HwDirection::InOut)
        {
            return Err(invalid("formal does not support inout ports"));
        }
        super::eligibility::check(design)?;
        for p in design.top_ports() {
            check_name(&p.name)?;
        }
        let pin = |id: SignalId| {
            design
                .top_ports()
                .iter()
                .find(|p| {
                    p.signal == id && p.direction == HwDirection::In && design.signal(id).width == 1
                })
                .map(|p| p.name.clone())
                .ok_or_else(|| {
                    invalid("formal requires a direct top input for every clock and reset")
                })
        };
        let [clock] = design.clocks.as_slice() else {
            return Err(invalid("formal requires exactly one top clock"));
        };
        let clock = pin(clock.signal)?;
        let synchronous_reset = match design.resets.as_slice() {
            [] if reset_cycles.unwrap_or(0) == 0 => None,
            [] => return Err(invalid("--reset-cycles requires a top reset input")),
            [reset] => {
                if reset.mode != HwResetMode::Sync {
                    return Err(invalid("formal requires a synchronous reset"));
                }
                let cycles = reset_cycles.unwrap_or(1);
                if cycles == 0 {
                    return Err(invalid(
                        "a declared reset must be asserted for at least one cycle",
                    ));
                }
                Some(Reset {
                    port: pin(reset.signal)?,
                    active_high: match reset.polarity {
                        HwResetPolarity::ActiveHigh => true,
                        HwResetPolarity::ActiveLow => false,
                        _ => return Err(invalid("unsupported reset polarity")),
                    },
                    cycles,
                })
            }
            _ => return Err(invalid("formal supports at most one top reset")),
        };
        let mut streams = streams.to_vec();
        streams.sort();
        if streams.windows(2).any(|w| w[0] == w[1]) {
            return Err(invalid("duplicate --assume-stream"));
        }
        let env = Self {
            clock,
            synchronous_reset,
            hold_valid_and_payload_after_stall: streams,
        };
        for prefix in &env.hold_valid_and_payload_after_stall {
            stream_ports(design, prefix, HwDirection::In)?;
            if ["valid", "payload"]
                .iter()
                .any(|field| env.is_control(&format!("{prefix}_{field}")))
            {
                return Err(invalid(
                    "Stream assumptions cannot constrain clock or reset",
                ));
            }
        }
        Ok(env)
    }

    pub fn reset_cycles(&self) -> u32 {
        self.synchronous_reset.as_ref().map_or(0, |r| r.cycles)
    }

    pub fn is_control(&self, name: &str) -> bool {
        name == self.clock
            || self
                .synchronous_reset
                .as_ref()
                .is_some_and(|r| r.port == name)
    }
}

#[derive(Debug, Serialize)]
pub(super) struct Plan {
    pub mode: Mode,
    pub top: String,
    pub module: String,
    pub parameters: BTreeMap<String, serde_json::Value>,
    pub environment: Environment,
    pub assertions: Vec<String>,
    #[serde(flatten)]
    pub properties: Option<Properties>,
    pub goal: Option<Goal>,
    pub depth: u32,
    pub solver_depth: u64,
    pub solver: args::Solver,
    pub timeout_seconds: u32,
}

impl Goal {
    pub fn resolve(c: &args::CoverOptions, design: &SimDesign) -> Result<Option<Self>> {
        if let Some(port) = &c.goal {
            require_port(design, port, HwDirection::Out, true)?;
            Ok(Some(Self::OutputHigh { port: port.clone() }))
        } else if let Some(stream) = &c.cover_stream {
            stream_ports(design, stream, HwDirection::Out)?;
            Ok(Some(Self::StallThenTransfer {
                stream: stream.clone(),
            }))
        } else if c.options.properties.is_some() {
            Ok(None)
        } else {
            Err(invalid(
                "cover requires --goal OUTPUT, --cover-stream SOURCE or a cover in --properties",
            ))
        }
    }
}

pub(super) fn parameters(design: &SimDesign) -> Result<BTreeMap<String, serde_json::Value>> {
    let top = &design.families[design.instances[0].template.0];
    let mut parameters = BTreeMap::new();
    for (key, value) in &top.parameters {
        check_name(key)?;
        let value = match *value {
            ParamValue::Bool(b) => b.into(),
            ParamValue::Nat(n) => n.into(),
        };
        parameters.insert(key.clone(), value);
    }
    Ok(parameters)
}

impl Plan {
    pub fn assumptions(&self) -> usize {
        self.environment.hold_valid_and_payload_after_stall.len() * 2
            + self.properties.as_ref().map_or(0, Properties::assumptions)
    }

    pub fn resolve(
        options: &args::Options,
        mode: Mode,
        mut goal: Option<Goal>,
        design: &SimDesign,
        bundle: &EmittedSvBundle,
    ) -> Result<(Self, String)> {
        if mode != Mode::Cover && design.assertions.is_empty() && options.properties.is_none() {
            return Err(invalid(
                "no instantiated Syl assertions in the selected top",
            ));
        }
        let environment =
            Environment::resolve(design, options.reset_cycles, &options.assume_streams)?;
        if let Some(Goal::StallThenTransfer { stream }) = &goal
            && environment.is_control(&format!("{stream}_ready"))
        {
            return Err(invalid("Stream ready cannot be a clock or reset"));
        }
        if options.depth <= environment.reset_cycles() {
            return Err(invalid(
                "--depth must include at least one cycle after reset",
            ));
        }
        let properties = options
            .properties
            .as_deref()
            .map(|path| Properties::load(path, design, &environment))
            .transpose()?;
        let mut assertions: Vec<_> = design
            .assertions
            .iter()
            .map(|a| a.source.path.clone())
            .collect();
        if let Some(p) = &properties {
            assertions.extend(p.assertions());
            for name in p.covers() {
                if mode != Mode::Cover || goal.is_some() {
                    return Err(invalid(
                        "a named cover requires cover mode and must be the only goal",
                    ));
                }
                goal = Some(Goal::Property {
                    name: name.to_owned(),
                });
            }
            if p.uses_past() && options.depth - environment.reset_cycles() < 2 {
                return Err(invalid("past requires at least two cycles after reset"));
            }
        }
        if mode == Mode::Cover && goal.is_none() {
            return Err(invalid("cover requires exactly one goal"));
        }
        if goal.is_none() && assertions.is_empty() {
            return Err(invalid(
                "no instantiated Syl assertions or host assertions in the selected top",
            ));
        }
        let top = &design.families[design.instances[0].template.0];
        let mut module = None;
        let mut sv = String::new();
        // The scoped emitter includes both branches of an open generate.
        // Only the concrete simulator can count the active properties.
        for file in bundle.files() {
            if file.module_name() == "SylFormalHarness" {
                return Err(invalid("reserved formal module name SylFormalHarness"));
            }
            if file.canonical_path() == top.module {
                module = Some(file.module_name().to_owned());
            }
            sv.push_str(file.content());
            sv.push('\n');
        }
        let module = module.ok_or_else(|| invalid("selected top was not emitted"))?;
        check_name(&module)?;
        let plan = Self {
            mode,
            top: options.target.name(design).into(),
            module,
            parameters: parameters(design)?,
            environment,
            assertions,
            properties,
            goal,
            depth: options.depth,
            // SMTBMC observes a registered check one state after its sampling edge.
            solver_depth: u64::from(options.depth) + 1,
            solver: options.solver,
            timeout_seconds: options.timeout,
        };
        Ok((plan, sv))
    }
}

pub(super) fn check_name(name: &str) -> Result<()> {
    if name.is_empty()
        || name.starts_with(|c: char| c.is_ascii_digit())
        || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
    {
        return Err(invalid(format!("unsupported formal identifier {name:?}")));
    }
    Ok(())
}

fn stream_ports(design: &SimDesign, prefix: &str, forward: HwDirection) -> Result<()> {
    check_name(prefix)?;
    let back = if forward == HwDirection::In {
        HwDirection::Out
    } else {
        HwDirection::In
    };
    require_port(design, &format!("{prefix}_valid"), forward, true)?;
    require_port(design, &format!("{prefix}_ready"), back, true)?;
    require_port(design, &format!("{prefix}_payload"), forward, false)
}

fn require_port(design: &SimDesign, name: &str, direction: HwDirection, bit: bool) -> Result<()> {
    if design.top_ports().iter().any(|p| {
        p.name == name && p.direction == direction && (!bit || design.signal(p.signal).width == 1)
    }) {
        Ok(())
    } else {
        let width = if bit { "single-bit " } else { "" };
        let role = if direction == HwDirection::In {
            "input"
        } else {
            "output"
        };
        Err(invalid(format!(
            "expected a {width}top {role} named {name:?}"
        )))
    }
}
