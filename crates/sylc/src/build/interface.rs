//! A port table for the physical top. Preserve symbolic widths and generic defaults.
use super::{Result, error};
use serde::{Deserialize, Serialize};
use std::fmt::Write;
use syl_session::instance::InstanceMode;
use syl_sim::{HwDirection, HwResetMode, HwResetPolarity, ParamValue};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Interface {
    pub canonical_path: Vec<String>,
    pub documentation: Option<String>,
    pub parameters: Vec<Parameter>,
    pub ports: Vec<Port>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Parameter {
    pub name: String,
    pub is_bool: bool,
    pub default_expr: Option<String>,
    pub documentation: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Port {
    pub name: String,
    pub source_name: String,
    pub direction: Direction,
    pub width_expr: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effective_width: Option<u64>,
    pub role: Role,
    pub domain: Option<String>,
    pub documentation: Option<String>,
}

#[derive(Clone, Copy, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Direction {
    Input,
    Output,
    Inout,
}

impl TryFrom<HwDirection> for Direction {
    type Error = Box<syl_span::Diagnostic>;

    fn try_from(value: HwDirection) -> Result<Self> {
        match value {
            HwDirection::In => Ok(Self::Input),
            HwDirection::Out => Ok(Self::Output),
            HwDirection::InOut => Ok(Self::Inout),
            _ => Err(error("unknown hardware port direction")),
        }
    }
}

impl Direction {
    fn label(self) -> &'static str {
        match self {
            Self::Input => "input",
            Self::Output => "output",
            Self::Inout => "inout",
        }
    }
}

#[derive(Clone, Copy, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase", deny_unknown_fields)]
pub(super) enum Role {
    Data,
    Clock,
    Reset {
        asynchronous: bool,
        active_low: bool,
    },
}

impl Role {
    pub fn from_domain(
        is_clock: bool,
        reset: Option<(HwResetMode, HwResetPolarity)>,
    ) -> Result<Self> {
        match (is_clock, reset) {
            (true, None) => Ok(Self::Clock),
            (false, None) => Ok(Self::Data),
            (false, Some((mode, polarity))) => Ok(Self::Reset {
                asynchronous: match mode {
                    HwResetMode::Sync => false,
                    HwResetMode::Async => true,
                    _ => return Err(error("unknown hardware reset mode")),
                },
                active_low: match polarity {
                    HwResetPolarity::ActiveHigh => false,
                    HwResetPolarity::ActiveLow => true,
                    _ => return Err(error("unknown hardware reset polarity")),
                },
            }),
            (true, Some(_)) => Err(error("port declared as both clock and reset")),
        }
    }

    pub fn label(self) -> String {
        match self {
            Self::Data => "data".into(),
            Self::Clock => "clock".into(),
            Self::Reset {
                asynchronous,
                active_low,
            } => format!(
                "{} reset, active {}",
                if asynchronous {
                    "asynchronous"
                } else {
                    "synchronous"
                },
                if active_low { "low" } else { "high" }
            ),
        }
    }
}

impl Interface {
    pub fn markdown(&self, top: &str, target: &crate::rtl::Target) -> String {
        let mut out = format!("# `{top}` interface\n\n");
        out.push_str(match target.mode {
            InstanceMode::Template => {
                "RTL mode **template**. Downstream instantiations can override parameters.\n\n"
            }
            InstanceMode::Concrete => {
                "RTL mode **concrete**. Top parameters are fixed in the delivered RTL.\n\n"
            }
        });
        if let Some(doc) = &self.documentation {
            writeln!(out, "{}\n", escape(doc)).unwrap();
        }
        if !self.parameters.is_empty() {
            out.push_str("## Parameters\n\n");
            out.push_str("| Name | Type | Default expression | Effective value | Description |\n|---|---|---|---|---|\n");
            for param in &self.parameters {
                writeln!(
                    out,
                    "| `{}` | {} | {} | {} | {} |",
                    param.name,
                    if param.is_bool { "bool" } else { "nat" },
                    param
                        .default_expr
                        .as_deref()
                        .map(code)
                        .unwrap_or_else(|| "required".into()),
                    match target.parameters.get(&param.name) {
                        Some(ParamValue::Nat(n)) => n.to_string(),
                        Some(ParamValue::Bool(b)) => b.to_string(),
                        None => "open".into(),
                    },
                    escape(param.documentation.as_deref().unwrap_or("")),
                )
                .unwrap();
            }
            out.push('\n');
        }
        out.push_str("## Ports\n\n");
        if self.ports.is_empty() {
            out.push_str("This top has no ports.\n");
            return out;
        }
        out.push_str("| RTL port | Syl name | Direction | Declared width | Effective bits | Role | Declared domain | Description |\n");
        out.push_str("|---|---|---|---|---|---|---|---|\n");
        for port in &self.ports {
            writeln!(
                out,
                "| `{}` | {} | {} | {} | {} | {} | {} | {} |",
                port.name,
                code(&port.source_name),
                port.direction.label(),
                code(&port.width_expr),
                port.effective_width
                    .map_or_else(|| "—".into(), |width| width.to_string()),
                port.role.label(),
                escape(port.domain.as_deref().unwrap_or("")),
                escape(port.documentation.as_deref().unwrap_or("")),
            )
            .unwrap();
        }
        out
    }
}

fn code(text: &str) -> String {
    if text.contains(['`', '|']) || text.contains(char::is_control) {
        escape(text)
    } else {
        format!("`{text}`")
    }
}

// Doc comments are text. Keep table structure, links and HTML under our control.
fn escape(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        match c {
            '\n' => out.push_str("<br>"),
            c if c.is_control() => out.push(' '),
            c if c.is_ascii_punctuation() && !matches!(c, '.' | ',' | '-' | '_') => {
                write!(out, "&#{};", u32::from(c)).unwrap();
            }
            _ => out.push(c),
        }
    }
    out
}
