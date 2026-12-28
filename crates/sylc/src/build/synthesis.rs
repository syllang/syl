//! Yosys runs an explicit, reproducible script over the same RTL consumed by downstream tools.
mod netlist;

use super::{
    BuildOptions, Bundle, Result, board, report,
    resources::{Resources, Target},
    tool::Workspace,
};
use crate::cli_error;
use clap::Args;
use netlist::Netlist;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, fmt::Write, path::Path};
use syl_session::AnalysisSnapshot;
use syl_sim::{ParamValue, SimDesign, SimError};
use syl_span::Diagnostic;

#[derive(Debug, PartialEq, Eq, Args)]
pub(crate) struct SynthOptions {
    #[command(flatten)]
    build: BuildOptions,
    /// Map this family (defaults to the board target or generic 4-LUTs).
    #[arg(long, value_enum)]
    target: Option<Target>,
    /// Run nextpnr-ice40 using --board and write routed.asc and route.json.
    #[arg(long)]
    place_route: bool,
    /// Override a top-level natural number or boolean parameter. Repeat for multiple parameters.
    #[arg(long = "param", value_name = "NAME=VALUE")]
    params: Vec<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Synthesis {
    pub target: Target,
    pub yosys: String,
    pub parameters: BTreeMap<String, ParameterValue>,
    pub port_widths: BTreeMap<String, u32>,
    pub memories: Vec<Memory>,
    pub rtl_path: Option<RtlPath>,
    pub resources: Resources,
    pub cells: BTreeMap<String, u64>,
    pub warnings: Vec<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Memory {
    name: String,
    width: u64,
    depth: u64,
    source: Option<String>,
}

#[derive(Serialize, Deserialize, PartialEq, Eq)]
#[serde(untagged)]
pub(super) enum ParameterValue {
    Nat(u64),
    Bool(bool),
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RtlPath {
    depth: usize,
    nodes: Vec<String>,
}

pub(super) fn error(message: impl Into<String>) -> Box<Diagnostic> {
    cli_error("E_SYNTH", message)
}

pub(crate) fn synthesize<'a>(
    snapshot: &AnalysisSnapshot,
    options: &SynthOptions,
    protected: impl Iterator<Item = &'a Path>,
) -> Result<()> {
    if options.place_route && options.build.board.is_none() {
        return Err(board::error("--place-route requires --board"));
    }
    let mut bundle = Bundle::emit(snapshot, &options.build)?;
    let params = crate::sim::parameters(&options.params).map_err(|e| error(e.message))?;
    let concrete = {
        let design = specialize(snapshot, &bundle.report.top, &params)?;
        bundle.canonicalize_images(&design)?;
        ConcreteTop::from_design(&design)?
    };
    if let Some(path) = &options.build.board {
        bundle.attach_board(path, &concrete.widths)?;
    }
    let board_target = bundle.report.board.as_ref().map(|board| board.target);
    if let (Some(target), Some(required)) = (options.target, board_target)
        && target != required
    {
        return Err(board::error("--target does not match the selected board"));
    }
    let target = options.target.or(board_target).unwrap_or(Target::Generic);
    let script = build_script(&bundle.report, target, &params);
    bundle.files.push(("synth.ys".into(), script));
    let workspace = Workspace::new(bundle.artifacts())?;
    let log = workspace.run("yosys", &["-Q", "-T", "-q", "-s", "synth.ys"])?;
    let rtl = workspace.read("rtl.json")?;
    let mapped = workspace.read("netlist.json")?;
    let path = workspace.read("rtl-path.txt")?;
    let top = &bundle.report.top;
    let netlist = Netlist::read(&rtl, top)?;
    let design = netlist.top(top)?;
    design.verify(&bundle.report.interface, &concrete)?;
    let post = Netlist::read(&mapped, top)?;
    let cells = post.top(top)?.cells();
    let warnings = log
        .lines()
        .filter(|line| line.contains("Warning:"))
        .map(str::to_owned)
        .collect();
    bundle.report.synthesis = Some(Synthesis {
        target,
        parameters: concrete.parameters,
        port_widths: concrete.widths,
        memories: design.memories(),
        rtl_path: RtlPath::read(top, &path),
        resources: Resources::count(target, &cells)?,
        cells,
        warnings,
        yosys: post.creator,
    });
    bundle.files.extend([
        ("rtl.json".into(), rtl),
        ("rtl-path.txt".into(), path),
        ("netlist.json".into(), mapped),
        ("yosys.log".into(), log),
    ]);
    if options.place_route {
        bundle.place_and_route(&workspace)?;
    }
    bundle.publish(snapshot, &options.build, protected)
}

/// Use the native specializer before synthesis. In SV a zero bit width can
/// silently become a two-bit range. Compare the concrete interface with Yosys.
pub(super) fn specialize(
    snapshot: &AnalysisSnapshot,
    top: &str,
    params: &BTreeMap<String, ParamValue>,
) -> Result<SimDesign> {
    let hw = snapshot
        .hwir()
        .ok_or_else(|| error("missing hardware graph"))?;
    SimDesign::from_hwir(hw, top, params).map_err(|e| match e {
        SimError::Invalid(reason) => error(reason),
        other => error(other.to_string()),
    })
}

pub(super) fn port_widths(design: &SimDesign) -> BTreeMap<String, u32> {
    design
        .top_ports()
        .iter()
        .map(|p| (p.name.clone(), design.signal(p.signal).width))
        .collect()
}

struct ConcreteTop {
    parameters: BTreeMap<String, ParameterValue>,
    widths: BTreeMap<String, u32>,
}

impl ConcreteTop {
    fn from_design(design: &SimDesign) -> Result<Self> {
        let family = design
            .instances
            .first()
            .and_then(|instance| design.instance_families().get(instance.template.0))
            .ok_or_else(|| error("missing specialized top"))?;
        let parameters = family
            .parameters
            .iter()
            .map(|(name, value)| {
                let value = match *value {
                    ParamValue::Bool(value) => ParameterValue::Bool(value),
                    ParamValue::Nat(value) => ParameterValue::Nat(value),
                };
                (name.clone(), value)
            })
            .collect();
        Ok(Self {
            parameters,
            widths: port_widths(design),
        })
    }
}

// Script tokens come only from the validated backend filelist, identifiers, numeric
// values and closed target enum. No user-supplied path or unparsed option is interpolated.
fn build_script(
    report: &report::BuildReport,
    target: Target,
    params: &BTreeMap<String, ParamValue>,
) -> String {
    let top = &report.top;
    let mut script = String::new();
    // A module's defaults can trip a guard even when all its instances are valid.
    // Parse every file, then elaborate the selected hierarchy with its actual parameters.
    for file in &report.filelist {
        writeln!(script, "read_verilog -sv -defer {file}").unwrap();
    }
    if !params.is_empty() {
        script.push_str("chparam");
        for param in &report.interface.parameters {
            let Some(&value) = params.get(&param.name) else {
                continue;
            };
            let literal = match value {
                ParamValue::Bool(b) => format!("1'b{}", u8::from(b)),
                // Match the SV backend's signed decimal width for large positive naturals.
                ParamValue::Nat(n) if n > i32::MAX as u64 => {
                    format!("{}'sd{n}", 65 - n.leading_zeros())
                }
                ParamValue::Nat(n) => n.to_string(),
            };
            write!(script, " -set {} {literal}", param.name).unwrap();
        }
        writeln!(script, " {top}").unwrap();
    }
    writeln!(script, "hierarchy -check -simcheck -top {top}").unwrap();
    // Lower internal tri-state muxes before checking for conflicting drivers.
    script.push_str("proc\nflatten\ntribuf -logic\nopt\n");
    script.push_str("select -assert-none t:$dlatch t:$adlatch t:$dlatchsr\ncheck -assert\n");
    script.push_str("write_json rtl.json\ntee -o rtl-path.txt ltp -noff\n");
    let mapper = match target {
        Target::Generic => "synth -flatten -lut 4",
        Target::Xc7 => "synth_xilinx -flatten -family xc7",
        Target::Ecp5 => "synth_ecp5",
        Target::Ice40 => report
            .board
            .as_ref()
            .map_or("synth_ice40", board::Board::mapper),
    };
    writeln!(
        script,
        "{mapper} -top {top}\ncheck -assert\nwrite_json netlist.json"
    )
    .unwrap();
    script
}

impl RtlPath {
    // ltp has a text-only interface. Omit the measurement on unfamiliar output.
    fn read(top: &str, text: &str) -> Option<Self> {
        let prefix = format!("Longest topological path in {top} (length=");
        let mut lines = text.lines();
        let depth: usize = lines
            .find_map(|line| line.strip_prefix(&prefix))?
            .strip_suffix("):")?
            .parse()
            .ok()?;
        let mut nodes = Vec::new();
        for i in 0..=depth {
            let (index, node) = lines.next()?.trim().split_once(": ")?;
            if index.parse::<usize>().ok()? != i || node.is_empty() {
                return None;
            }
            nodes.push(node.to_owned());
        }
        Some(Self { depth, nodes })
    }
}

impl Synthesis {
    pub fn validate(&self, interface: &super::interface::Interface) -> Result<()> {
        if self.port_widths.len() != interface.ports.len()
            || interface.ports.iter().any(|p| {
                self.port_widths
                    .get(&p.name)
                    .is_none_or(|&width| width == 0)
            })
            || self.parameters.len() != interface.parameters.len()
            || interface.parameters.iter().any(|p| {
                self.parameters
                    .get(&p.name)
                    .is_none_or(|v| matches!(v, ParameterValue::Bool(_)) != p.is_bool)
            })
        {
            return Err(report::error(
                "inconsistent parameter or port specialization",
            ));
        }
        if !self.yosys.starts_with("Yosys ")
            || self.yosys.contains(char::is_control)
            || self.resources != Resources::count(self.target, &self.cells)?
            || self.cells.iter().any(|(name, count)| {
                name.is_empty() || name.contains(char::is_control) || *count == 0
            })
        {
            return Err(report::error(
                "inconsistent Yosys evidence in synthesis report",
            ));
        }
        if self
            .rtl_path
            .as_ref()
            .is_some_and(|p| p.depth.checked_add(1) != Some(p.nodes.len()))
        {
            return Err(report::error("invalid RTL path length"));
        }
        if self
            .memories
            .iter()
            .any(|m| m.name.is_empty() || m.name.contains(char::is_control))
        {
            return Err(report::error("invalid memory name"));
        }
        self.memory_bits()?;
        Ok(())
    }

    pub fn memory_bits(&self) -> Result<u64> {
        self.memories.iter().try_fold(0u64, |total, memory| {
            memory
                .width
                .checked_mul(memory.depth)
                .filter(|&bits| bits > 0)
                .and_then(|bits| total.checked_add(bits))
                .ok_or_else(|| report::error("invalid or overflowing RTL memory dimensions"))
        })
    }

    pub fn describe(&self, text: &mut String) -> Result<()> {
        let version = self
            .yosys
            .split_whitespace()
            .take(2)
            .collect::<Vec<_>>()
            .join(" ");
        let label = if self.target == Target::Generic {
            "generic 4-LUT"
        } else {
            self.target.name()
        };
        writeln!(text, "{version}  {label} mapped primitives").unwrap();
        if !self.parameters.is_empty() {
            text.push_str("  Parameters");
            for (name, value) in &self.parameters {
                match value {
                    ParameterValue::Nat(n) => write!(text, " {name}={n}"),
                    ParameterValue::Bool(b) => write!(text, " {name}={b}"),
                }
                .unwrap();
            }
            text.push('\n');
        }
        let count = |n: Option<u64>| n.map(|v| v.to_string()).unwrap_or_else(|| "n/a".into());
        writeln!(
            text,
            "  LUT {}  FF {}  BRAM {}  DSP {}",
            self.resources.lut,
            self.resources.ff,
            count(self.resources.bram),
            count(self.resources.dsp),
        )
        .unwrap();
        writeln!(
            text,
            "  RTL memory arrays {}  bits {}",
            self.memories.len(),
            self.memory_bits()?
        )
        .unwrap();
        for memory in &self.memories {
            writeln!(
                text,
                "    {}  {} words × {} bits",
                memory.name, memory.depth, memory.width
            )
            .unwrap();
        }
        if let Some(path) = &self.rtl_path {
            writeln!(
                text,
                "  Longest pre-map RTL path {} cells (Yosys ltp -noff)",
                path.depth
            )
            .unwrap();
        }
        if !self.warnings.is_empty() {
            writeln!(text, "  Yosys warnings {} (yosys.log)", self.warnings.len()).unwrap();
        }
        Ok(())
    }
}
