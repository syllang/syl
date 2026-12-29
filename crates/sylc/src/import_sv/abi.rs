//! The concrete contract shared by the Syl declaration, adapter and binding.
use super::{
    Result, invalid,
    options::{Request, sv_identifier, syl_identifier},
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Abi {
    pub module: String,
    pub cell: String,
    pub domain: Option<String>,
    pub parameters: Vec<Parameter>,
    pub ports: Vec<Port>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Parameter {
    pub name: String,
    pub width: u32,
    pub signed: bool,
    /// Decimal string so JSON clients can retain all 64 bits.
    pub value: String,
    pub literal: String,
    pub overridden: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Direction {
    Input,
    Output,
    Inout,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Role {
    Data,
    Clock,
    Reset,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Port {
    pub sv_name: String,
    pub syl_name: String,
    pub direction: Direction,
    pub role: Role,
    pub syl_type: String,
    pub signed: bool,
    /// Total packed width at the Syl adapter boundary.
    pub width: u32,
    pub packed: Vec<Range>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unpacked: Option<ArrayLayout>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ArrayLayout {
    pub dimensions: Vec<Range>,
    pub element_width: u32,
    pub lanes: u32,
    pub order: LaneOrder,
    pub two_state: bool,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum LaneOrder {
    AscendingRightmostFastestLsbFirst,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Range {
    pub left: u32,
    pub right: u32,
}

impl Range {
    pub fn len(self) -> u32 {
        self.left.abs_diff(self.right) + 1
    }
}

#[derive(Default)]
pub(super) struct Shape {
    pub signed: bool,
    pub two_state: bool,
    pub packed: Vec<Range>,
    pub unpacked: Vec<Range>,
}

fn width<'a>(name: &str, mut dimensions: impl Iterator<Item = &'a Range>) -> Result<u32> {
    dimensions.try_fold(1u32, |w, dim| {
        w.checked_mul(dim.len())
            .filter(|w| *w <= i32::MAX as u32)
            .ok_or_else(|| invalid(format!("width of '{name}' exceeds the SV index range")))
    })
}

impl Parameter {
    pub fn new(request: &Request, name: &str, shape: Shape, bits: u64) -> Result<Self> {
        sv_identifier(name)?;
        if !shape.unpacked.is_empty() {
            return Err(invalid(format!(
                "unsupported unpacked array parameter '{name}'"
            )));
        }
        let width = width(name, shape.packed.iter())?;
        if width > 64 || (width < 64 && bits >> width != 0) {
            return Err(invalid(format!(
                "unsupported width or value for parameter '{name}'"
            )));
        }
        let value = if shape.signed && bits & (1 << (width - 1)) != 0 {
            i128::from(bits) - (1i128 << width)
        } else {
            i128::from(bits)
        };
        let requested = request.params.get(name);
        if let Some(original) = requested
            && *original != value
        {
            return Err(invalid(format!(
                "--param {name}={original} elaborated as {value} at width {width}, refusing implicit conversion"
            )));
        }
        let sign = if shape.signed { "s" } else { "" };
        Ok(Self {
            name: name.into(),
            width,
            signed: shape.signed,
            value: value.to_string(),
            literal: format!("{width}'{sign}h{bits:x}"),
            overridden: requested.is_some(),
        })
    }
}

impl Port {
    pub fn new(request: &Request, name: &str, direction: Direction, shape: Shape) -> Result<Self> {
        sv_identifier(name)?;
        let syl_name = request.ports.get(name).map_or(name, String::as_str);
        syl_identifier(syl_name)?;
        let element_width = width(name, shape.packed.iter())?;
        let width = width(name, shape.packed.iter().chain(&shape.unpacked))?;
        let (role, mut syl_type) = if request.clock.as_deref() == Some(name) {
            let ty = request
                .domain
                .as_ref()
                .map_or_else(|| "Clock".into(), |d| format!("Clock<{d}>"));
            (Role::Clock, ty)
        } else if let Some(reset) = &request.reset
            && reset.name == name
        {
            let domain = request
                .domain
                .as_ref()
                .map(|d| format!("{d}, "))
                .unwrap_or_default();
            let mode = if reset.asynchronous { "Async" } else { "Sync" };
            let polarity = if reset.low { "ActiveLow" } else { "ActiveHigh" };
            (Role::Reset, format!("Reset<{domain}{mode}, {polarity}>"))
        } else {
            let ty = match (shape.signed, element_width) {
                (true, _) => format!("SInt<{element_width}>"),
                (false, 1) => "Bit".into(),
                (false, _) => format!("UInt<{element_width}>"),
            };
            (Role::Data, ty)
        };
        if role != Role::Data
            && (direction != Direction::Input
                || width != 1
                || shape.signed
                || !shape.unpacked.is_empty())
        {
            return Err(invalid(format!(
                "control port '{name}' must be a one-bit unsigned input"
            )));
        }
        let unpacked = if shape.unpacked.is_empty() {
            None
        } else {
            if direction == Direction::Inout {
                return Err(invalid(format!(
                    "unsupported unpacked inout port '{name}', use a packed pad bus"
                )));
            }
            let lanes = width / element_width;
            syl_type = format!("[{lanes}] {syl_type}");
            Some(ArrayLayout {
                dimensions: shape.unpacked,
                element_width,
                lanes,
                order: LaneOrder::AscendingRightmostFastestLsbFirst,
                two_state: shape.two_state,
            })
        };
        Ok(Self {
            sv_name: name.into(),
            syl_name: syl_name.into(),
            direction,
            role,
            syl_type,
            signed: shape.signed,
            width,
            packed: shape.packed,
            unpacked,
        })
    }
}

impl Abi {
    pub fn new(request: &Request, parameters: Vec<Parameter>, ports: Vec<Port>) -> Result<Self> {
        if ports.is_empty() {
            return Err(invalid(
                "expected a module with at least one supported port",
            ));
        }
        let mut names = BTreeSet::new();
        if let Some(name) = request.domain.as_deref() {
            names.insert(name);
        }
        for port in &ports {
            if port.syl_name == request.cell {
                return Err(invalid(format!(
                    "adapter name '{}' conflicts with a port, use --name or --port to rename it",
                    request.cell
                )));
            }
            if !names.insert(&port.syl_name) {
                return Err(invalid(format!(
                    "duplicate Syl port or domain '{}'",
                    port.syl_name
                )));
            }
        }
        for name in request
            .ports
            .keys()
            .chain(request.clock.iter())
            .chain(request.reset.iter().map(|reset| &reset.name))
        {
            if !ports.iter().any(|port| port.sv_name == *name) {
                return Err(invalid(format!("unknown SV port '{name}'")));
            }
        }
        for name in request.params.keys() {
            if !parameters.iter().any(|param| param.name == *name) {
                return Err(invalid(format!("unknown SV parameter '{name}'")));
            }
        }
        Ok(Self {
            module: request.module.clone(),
            cell: request.cell.clone(),
            domain: request.domain.clone(),
            ports,
            parameters,
        })
    }
}
