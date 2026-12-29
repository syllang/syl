//! Saved reports are data. Reading one never reloads a project, invokes tools or follows paths inside it.
use super::{
    Result,
    binding::{self, External},
    board::Board,
    identifier,
    image::{self, Image},
    interface::{Interface, Role},
    resources::Resources,
    route::Placement,
    synthesis::{ParameterValue, Synthesis},
    write_stdout,
};
use crate::cli_error;
use clap::Args;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write,
    fs,
    path::{Path, PathBuf},
};
use syl_session::{hardware::Bindings, instance::InstanceMode};
use syl_sim::ParamValue;
use syl_span::Diagnostic;

#[derive(Debug, PartialEq, Eq, Args)]
pub(crate) struct ReportOptions {
    /// A report.json file or the directory containing it.
    #[arg(default_value = "build/report.json", value_name = "PATH")]
    path: PathBuf,
    /// Subtract mapped resources in a previous report for this top and target.
    #[arg(long, value_name = "PATH")]
    compare: Option<PathBuf>,
    /// Print a versioned JSON document to stdout.
    #[arg(long)]
    json: bool,
}

pub(crate) fn report(options: &ReportOptions) -> Result<()> {
    let report = BuildReport::read(&options.path)?;
    let output = match &options.compare {
        Some(path) => report.compare(&BuildReport::read(path)?, options.json)?,
        None => report.render(options.json)?,
    };
    write_stdout(&output)
}

pub(super) fn error(message: impl Into<String>) -> Box<Diagnostic> {
    cli_error("E_REPORT", message)
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct BuildReport {
    pub schema_version: u32,
    pub top: String,
    /// Reports predating concrete delivery described open RTL templates.
    #[serde(default = "crate::rtl::template")]
    pub mode: InstanceMode,
    #[serde(default, with = "syl_session::instance::parameters")]
    pub parameters: Bindings,
    /// Dependency order from the backend. Only the selected modules have generated SV.
    pub modules: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bindings: Vec<External>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub memory_images: Vec<Image>,
    pub filelist: Vec<String>,
    pub interface: Interface,
    pub board: Option<Board>,
    pub synthesis: Option<Synthesis>,
    pub place_route: Option<Placement>,
}

impl BuildReport {
    fn read(path: &Path) -> Result<Self> {
        let path = if path.is_dir() {
            path.join("report.json")
        } else {
            path.to_owned()
        };
        if !path.is_file() {
            return Err(error(format!(
                "expected a report file at {}",
                path.display()
            )));
        }
        let bytes =
            fs::read(&path).map_err(|e| error(format!("cannot read {}: {e}", path.display())))?;
        let report: Self = serde_json::from_slice(&bytes)
            .map_err(|e| error(format!("invalid {}: {e}", path.display())))?;
        report
            .validate()
            .map_err(|e| error(format!("invalid {}: {}", path.display(), e.message)))?;
        Ok(report)
    }

    pub fn validate(&self) -> Result<()> {
        if self.schema_version != 1 {
            return Err(error(format!(
                "unsupported report schema version {}",
                self.schema_version
            )));
        }
        if let Some(board) = &self.board {
            board.validate(&self.interface)?;
            if self
                .synthesis
                .as_ref()
                .is_some_and(|s| s.target != board.target)
            {
                return Err(error("synthesis target differs from board"));
            }
        }
        if let Some(synthesis) = &self.synthesis {
            synthesis.validate(&self.interface)?;
        }
        if let Some(route) = &self.place_route {
            let (Some(board), Some(_)) = (&self.board, &self.synthesis) else {
                return Err(error("placement requires board and synthesis data"));
            };
            route.validate(board)?;
        }
        let unique: BTreeSet<_> = self.modules.iter().collect();
        if !unique.contains(&self.top)
            || unique.len() != self.modules.len()
            || self.modules.iter().any(|name| !identifier(name))
            || !binding::valid_filelist(&self.bindings, &self.modules, &self.filelist)
        {
            return Err(error(
                "inconsistent top, modules or filelist in build report",
            ));
        }
        image::validate(&self.memory_images, &self.filelist)?;
        let concrete = self.mode == InstanceMode::Concrete;
        let expected = if concrete {
            self.interface.parameters.len()
        } else {
            0
        };
        if self.parameters.len() != expected {
            return Err(error("parameter count differs from the RTL mode"));
        }
        let mut names = BTreeSet::new();
        for parameter in &self.interface.parameters {
            if concrete {
                let Some(&value) = self.parameters.get(&parameter.name) else {
                    return Err(error("missing concrete top parameter"));
                };
                if parameter.is_bool != matches!(value, ParamValue::Bool(_))
                    || self.synthesis.as_ref().is_some_and(|s| {
                        s.parameters.get(&parameter.name) != Some(&ParameterValue::from(value))
                    })
                {
                    return Err(error("inconsistent concrete top parameter"));
                }
            }
            if !identifier(&parameter.name) || !names.insert(&parameter.name) {
                return Err(error("invalid parameter in build report"));
            }
        }
        for port in &self.interface.ports {
            if concrete {
                let width = syl_session::hardware::dimension(&port.width_expr, &self.parameters)
                    .map_err(error)?;
                if port.effective_width != Some(u64::from(width))
                    || self
                        .synthesis
                        .as_ref()
                        .is_some_and(|s| s.port_widths.get(&port.name) != Some(&width))
                {
                    return Err(error(format!(
                        "inconsistent effective width of {}",
                        port.name
                    )));
                }
            } else if port.effective_width.is_some() {
                return Err(error("template port has a fixed width in the report"));
            }
            if !identifier(&port.name)
                || !names.insert(&port.name)
                || port
                    .domain
                    .as_deref()
                    .is_some_and(|d| d.contains(char::is_control))
            {
                return Err(error("invalid port in build report"));
            }
        }
        Ok(())
    }

    pub fn render(&self, json: bool) -> Result<String> {
        if json {
            return json_text(self);
        }
        let mut text = format!(
            "{}  modules {}  ports {}\n",
            self.top,
            self.modules.len(),
            self.interface.ports.len()
        );
        match self.mode {
            InstanceMode::Template => text.push_str("  RTL mode  template\n"),
            InstanceMode::Concrete => {
                text.push_str("  RTL mode  concrete\n");
                for (name, value) in &self.parameters {
                    match value {
                        ParamValue::Nat(n) => writeln!(text, "  {name} = {n}"),
                        ParamValue::Bool(b) => writeln!(text, "  {name} = {b}"),
                    }
                    .unwrap();
                }
                for port in &self.interface.ports {
                    if let Some(bits) = port.effective_width {
                        writeln!(
                            text,
                            "  {}  width {} = {bits} bits",
                            port.name, port.width_expr
                        )
                        .unwrap();
                    }
                }
            }
        }
        for image in &self.memory_images {
            writeln!(text, "  Memory image {}", image.file).unwrap();
        }
        for binding in &self.bindings {
            writeln!(
                text,
                "  External {}  sources {}",
                binding.cell,
                binding.sources.len()
            )
            .unwrap();
        }
        for port in &self.interface.ports {
            if port.role != Role::Data {
                write!(text, "  {}  {}", port.name, port.role.label()).unwrap();
                if let Some(domain) = &port.domain {
                    write!(text, "  domain {domain}").unwrap();
                }
                text.push('\n');
            }
        }
        if let Some(board) = &self.board {
            board.describe(&mut text);
        }
        if let Some(synthesis) = &self.synthesis {
            synthesis.describe(&mut text)?;
            if let Some(route) = &self.place_route {
                route.describe(&mut text);
            } else {
                text.push_str("Physical timing unavailable without place and route.\n");
            }
        } else {
            text.push_str("Synthesis and timing unavailable for an RTL-only build.\n");
        }
        Ok(text)
    }
}

fn json_text(value: &impl Serialize) -> Result<String> {
    serde_json::to_string_pretty(value)
        .map(|s| s + "\n")
        .map_err(|e| error(format!("cannot serialize report: {e}")))
}

#[derive(Serialize)]
struct Comparison<'a> {
    #[serde(flatten)]
    current: &'a BuildReport,
    delta: Delta<'a>,
}

#[derive(Serialize)]
struct Delta<'a> {
    previous_yosys: &'a str,
    previous_parameters: &'a BTreeMap<String, ParameterValue>,
    resources: Resources<i128>,
    memory_bits: i128,
    changed_cells: BTreeMap<&'a str, i128>,
}

impl BuildReport {
    fn compare(&self, previous: &Self, json: bool) -> Result<String> {
        if self.top != previous.top
            || self.interface.canonical_path != previous.interface.canonical_path
        {
            return Err(error("cannot compare reports for different hardware tops"));
        }
        let (Some(current), Some(prior)) = (&self.synthesis, &previous.synthesis) else {
            return Err(error("--compare requires two synthesis reports"));
        };
        if self.board.as_ref().map(Board::mapper) != previous.board.as_ref().map(Board::mapper) {
            return Err(error("cannot compare reports for different board mappings"));
        }
        if current.target != prior.target {
            return Err(error(
                "cannot compare reports for different synthesis targets",
            ));
        }
        let mut changed_cells = BTreeMap::new();
        for kind in current.cells.keys().chain(prior.cells.keys()) {
            let count = |s: &Synthesis| i128::from(s.cells.get(kind).copied().unwrap_or_default());
            let difference = count(current) - count(prior);
            if difference != 0 {
                changed_cells.insert(kind.as_str(), difference);
            }
        }
        let delta = Delta {
            previous_yosys: &prior.yosys,
            previous_parameters: &prior.parameters,
            resources: current.resources.difference(&prior.resources),
            memory_bits: i128::from(current.memory_bits()?) - i128::from(prior.memory_bits()?),
            changed_cells,
        };
        if json {
            return json_text(&Comparison {
                current: self,
                delta,
            });
        }
        let mut text = self.render(false)?;
        text.push_str("Resource change (current minus previous)\n");
        let count = |n: Option<i128>| n.map(|v| format!("{v:+}")).unwrap_or_else(|| "n/a".into());
        writeln!(
            text,
            "  LUT {:+}  FF {:+}  BRAM {}  DSP {}  RTL memory bits {:+}",
            delta.resources.lut,
            delta.resources.ff,
            count(delta.resources.bram),
            count(delta.resources.dsp),
            delta.memory_bits,
        )
        .unwrap();
        if current.parameters != prior.parameters {
            text.push_str("  Parameter values differ.\n");
        }
        if current.yosys != prior.yosys {
            text.push_str("  Yosys builds differ.\n");
        }
        Ok(text)
    }
}
