//! The board contract covers one external clock and fully pinned iCE40 designs.
//! Parse the supported PCF subset as data before emitting normalized constraints.
use super::{
    Bundle, Result, identifier,
    interface::{Direction, Interface, Role},
    resources::Target,
};
use crate::cli_error;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write,
    fs,
    path::Path,
};
use syl_span::Diagnostic;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Board {
    schema_version: u32,
    pub name: String,
    pub target: Target,
    pub device: String,
    pub package: String,
    constraints: String,
    pub clock: String,
    pub frequency_mhz: f64,
}

pub(super) fn error(message: impl Into<String>) -> Box<Diagnostic> {
    cli_error("E_BOARD", message)
}

impl Bundle {
    pub(super) fn attach_board(
        &mut self,
        path: &Path,
        widths: &BTreeMap<String, u32>,
    ) -> Result<()> {
        let path = if path.is_dir() {
            path.join("board.toml")
        } else {
            path.to_owned()
        };
        let mut board: Board = toml::from_str(&read_file(&path)?)
            .map_err(|e| error(format!("invalid {}: {e}", path.display())))?;
        board.validate(&self.report.interface)?;
        let pcf = Path::new(&board.constraints);
        if pcf.has_root() || pcf.extension().is_none_or(|s| s != "pcf") {
            return Err(error("constraints must be a relative .pcf path"));
        }
        let pcf = path.parent().unwrap_or(Path::new(".")).join(pcf);
        let pins = pin_constraints(&read_file(&pcf)?, widths)?;
        self.protected.extend([path, pcf]);
        board.constraints = "board.pcf".into();
        let manifest = toml::to_string_pretty(&board)
            .map_err(|e| error(format!("cannot serialize board manifest: {e}")))?;
        let clock = &board.clock;
        let period = 1_000.0 / board.frequency_mhz;
        let sdc = format!("create_clock -name {clock} -period {period} [get_ports {clock}]\n");
        self.files.extend([
            ("board.toml".into(), manifest),
            ("board.pcf".into(), pins),
            ("board.sdc".into(), sdc),
        ]);
        self.report.board = Some(board);
        Ok(())
    }
}

fn read_file(path: &Path) -> Result<String> {
    if !path.is_file() {
        return Err(error(format!(
            "expected a board input file at {}",
            path.display()
        )));
    }
    fs::read_to_string(path).map_err(|e| error(format!("cannot read {}: {e}", path.display())))
}

impl Board {
    pub fn validate(&self, interface: &Interface) -> Result<()> {
        if self.schema_version != 1 {
            return Err(error(format!(
                "unsupported board schema version {}",
                self.schema_version
            )));
        }
        if self.name.trim().is_empty() || self.name.contains(char::is_control) {
            return Err(error("invalid board name"));
        }
        if self.target != Target::Ice40 {
            return Err(error(
                "board manifests require an ice40 target with PCF constraints",
            ));
        }
        if !matches!(
            self.device.as_str(),
            "lp384"
                | "lp1k"
                | "lp4k"
                | "lp8k"
                | "hx1k"
                | "hx4k"
                | "hx8k"
                | "up3k"
                | "up5k"
                | "u1k"
                | "u2k"
                | "u4k"
        ) {
            return Err(error("unsupported nextpnr-ice40 device"));
        }
        if !self.package.starts_with(|c: char| c.is_ascii_alphabetic())
            || !self
                .package
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | ':' | '_'))
        {
            return Err(error("invalid iCE40 package name"));
        }
        let clocks = interface
            .ports
            .iter()
            .filter(|port| port.role == Role::Clock)
            .collect::<Vec<_>>();
        if !identifier(&self.clock)
            || self.clock.contains('$')
            || !matches!(clocks.as_slice(), [port] if port.direction == Direction::Input && port.name == self.clock)
        {
            return Err(error(
                "board clock must match the sole top-level Clock input",
            ));
        }
        let mhz = self.frequency_mhz as f32;
        let period = 1_000.0 / mhz;
        if !mhz.is_finite() || mhz <= 0.0 || !period.is_finite() || period <= 0.0 {
            return Err(error(
                "frequency_mhz must specify a positive finite clock constraint",
            ));
        }
        Ok(())
    }

    pub fn describe(&self, text: &mut String) {
        writeln!(
            text,
            "{}  {} {}  {} constraint {} MHz",
            self.name, self.device, self.package, self.clock, self.frequency_mhz
        )
        .unwrap();
    }

    pub fn mapper(&self) -> &'static str {
        match self.device.as_str() {
            "up3k" | "up5k" => "synth_ice40 -device u -dsp",
            "u1k" | "u2k" | "u4k" => "synth_ice40 -device u",
            name if name.starts_with("lp") => "synth_ice40 -device lp",
            _ => "synth_ice40 -device hx",
        }
    }
}

fn pin_constraints(source: &str, widths: &BTreeMap<String, u32>) -> Result<String> {
    let mut pins = BTreeSet::new();
    let mut nets = BTreeMap::new();
    let mut covered = BTreeMap::<&str, usize>::new();
    for (index, line) in source.lines().enumerate() {
        let line = line.split_once('#').map_or(line, |(data, _)| data).trim();
        if line.is_empty() {
            continue;
        }
        let fields = line.split_whitespace().collect::<Vec<_>>();
        let line_error = |message: &str| error(format!("PCF line {}: {message}", index + 1));
        let ["set_io", net, pin] = fields.as_slice() else {
            return Err(line_error("expected set_io PORT PIN"));
        };
        if !pin.bytes().all(|b| b.is_ascii_alphanumeric()) || pin.starts_with('0') {
            return Err(line_error("invalid package pin"));
        }
        if !pins.insert(pin.to_ascii_uppercase()) {
            return Err(line_error("duplicate package pin"));
        }
        let (name, bit) = match net.split_once('[') {
            Some((name, rest)) => {
                let bit = rest
                    .strip_suffix(']')
                    .and_then(|s| s.parse::<u32>().ok())
                    .filter(|i| format!("{i}]") == rest)
                    .ok_or_else(|| line_error("invalid port index"))?;
                (name, Some(bit))
            }
            None => (*net, None),
        };
        let width = widths
            .get(name)
            .ok_or_else(|| line_error("unknown top port"))?;
        match (*width, bit) {
            (1, None) => {}
            (n, Some(i)) if n > 1 && i < n => {}
            _ => return Err(line_error("pin must select one valid port bit")),
        }
        if nets.insert(*net, *pin).is_some() {
            return Err(line_error("duplicate pin assignment for port"));
        }
        *covered.entry(name).or_default() += 1;
    }
    for (name, &width) in widths {
        if covered.get(name.as_str()).copied().unwrap_or_default() != width as usize {
            return Err(error(format!(
                "missing PCF constraint for one or more bits of {name}"
            )));
        }
    }
    let mut pcf = String::new();
    for (net, pin) in nets {
        writeln!(pcf, "set_io {net} {pin}").unwrap();
    }
    Ok(pcf)
}
