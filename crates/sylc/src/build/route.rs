//! nextpnr estimates routed delays. Never derive frequency from an RTL path or the requested clock.
use super::{Bundle, Result, board::Board, tool::Workspace};
use crate::cli_error;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write,
};
use syl_span::Diagnostic;

const TOOL: &str = "nextpnr-ice40";
const SEED: u32 = 1;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Placement {
    nextpnr: String,
    seed: u32,
    utilization: BTreeMap<String, Usage>,
    timing: Option<Timing>,
    warnings: Vec<String>,
}

#[derive(Serialize, Deserialize)]
struct Usage {
    used: u64,
    available: u64,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Timing {
    clock_net: String,
    constraint_mhz: f64,
    achieved_mhz: f64,
    critical_paths: Vec<CriticalPath>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CriticalPath {
    from: String,
    to: String,
    start: String,
    end: String,
    delay_ns: f64,
    sources: BTreeSet<String>,
}

#[derive(Deserialize)]
struct NextpnrReport {
    utilization: BTreeMap<String, Usage>,
    fmax: BTreeMap<String, Frequency>,
    critical_paths: Vec<Path>,
}

#[derive(Deserialize)]
struct Frequency {
    achieved: f64,
    constraint: f64,
}

#[derive(Deserialize)]
struct Path {
    from: String,
    to: String,
    path: Vec<Segment>,
}

#[derive(Deserialize)]
struct Segment {
    delay: f64,
    from: Endpoint,
    to: Endpoint,
    #[serde(default)]
    sources: Vec<String>,
}

#[derive(Deserialize)]
struct Endpoint {
    cell: String,
    port: String,
}

fn error(message: impl Into<String>) -> Box<Diagnostic> {
    cli_error("E_ROUTE", message)
}

impl Bundle {
    pub(super) fn place_and_route(&mut self, workspace: &Workspace) -> Result<()> {
        let board = self
            .report
            .board
            .as_ref()
            .ok_or_else(|| error("--place-route requires --board"))?;
        let version = workspace.run(TOOL, &["--version"])?;
        // Device and package are validated board fields. All filenames are fixed
        // inside the private workspace. nextpnr enforces complete PCF coverage.
        let log = workspace.run(
            TOOL,
            &[
                &format!("--{}", board.device),
                "--package",
                &board.package,
                "--freq",
                &board.frequency_mhz.to_string(),
                "--seed",
                &SEED.to_string(),
                "--json",
                "netlist.json",
                "--pcf",
                "board.pcf",
                "--asc",
                "routed.asc",
                "--report",
                "route.json",
            ],
        )?;
        let asc = workspace.read("routed.asc")?;
        if asc.trim().is_empty() {
            return Err(error("nextpnr produced no routed configuration"));
        }
        let raw = workspace.read("route.json")?;
        let result: NextpnrReport = serde_json::from_str(&raw)
            .map_err(|e| error(format!("invalid nextpnr JSON report: {e}")))?;
        let placement = Placement {
            nextpnr: version.split_whitespace().collect::<Vec<_>>().join(" "),
            seed: SEED,
            warnings: log
                .lines()
                .filter(|line| line.contains("Warning:"))
                .map(str::to_owned)
                .collect(),
            timing: result.timing()?,
            utilization: result.utilization,
        };
        placement.validate(board)?;
        self.report.place_route = Some(placement);
        self.files.extend([
            ("routed.asc".into(), asc),
            ("route.json".into(), raw),
            ("nextpnr.log".into(), log),
        ]);
        Ok(())
    }
}

impl NextpnrReport {
    fn timing(&self) -> Result<Option<Timing>> {
        let Some((net, fmax)) = self.fmax.first_key_value() else {
            // A design with no register-to-register path can be routed yet have no Fmax.
            return Ok(None);
        };
        if self.fmax.len() != 1 {
            return Err(error("expected one constrained clock in the routed design"));
        }
        let mut critical_paths = Vec::new();
        for path in &self.critical_paths {
            if !clock_edge(&path.from, net) || !clock_edge(&path.to, net) {
                // Keep unconstrained I/O paths only in the raw nextpnr report.
                continue;
            }
            let (Some(first), Some(last)) = (path.path.first(), path.path.last()) else {
                return Err(error("empty nextpnr critical path"));
            };
            critical_paths.push(CriticalPath {
                from: path.from.clone(),
                to: path.to.clone(),
                start: format!("{}.{}", first.from.cell, first.from.port),
                end: format!("{}.{}", last.to.cell, last.to.port),
                delay_ns: path.path.iter().map(|s| s.delay).sum(),
                sources: path
                    .path
                    .iter()
                    .flat_map(|s| s.sources.iter().cloned())
                    .collect(),
            });
        }
        Ok(Some(Timing {
            clock_net: net.clone(),
            constraint_mhz: fmax.constraint,
            achieved_mhz: fmax.achieved,
            critical_paths,
        }))
    }
}

fn clock_edge(edge: &str, net: &str) -> bool {
    matches!(edge.split_once(' '), Some(("posedge" | "negedge", name)) if name == net)
}

impl Placement {
    pub fn validate(&self, board: &Board) -> Result<()> {
        if !self.nextpnr.contains("nextpnr")
            || self.nextpnr.contains(char::is_control)
            || self
                .utilization
                .get("ICESTORM_LC")
                .is_none_or(|usage| usage.available == 0)
            || self
                .utilization
                .values()
                .any(|usage| usage.used > usage.available)
        {
            return Err(error("missing or inconsistent nextpnr placement data"));
        }
        if let Some(timing) = &self.timing {
            let clock = &board.clock;
            let suffix = timing.clock_net.strip_prefix(clock);
            if !matches!(suffix, Some("" | "$SB_IO_IN" | "$SB_IO_IN_$glb_clk"))
                || !timing.constraint_mhz.is_finite()
                || (timing.constraint_mhz / board.frequency_mhz - 1.0).abs() > 1e-6
            {
                return Err(error("routed clock does not match the board constraint"));
            }
            if !timing.achieved_mhz.is_finite() || timing.achieved_mhz < timing.constraint_mhz {
                return Err(error("routed clock failed to meet the board constraint"));
            }
            if timing.critical_paths.iter().any(|p| {
                !clock_edge(&p.from, &timing.clock_net)
                    || !clock_edge(&p.to, &timing.clock_net)
                    || !p.delay_ns.is_finite()
                    || p.delay_ns < 0.0
            }) {
                return Err(error("invalid routed critical path"));
            }
        }
        Ok(())
    }

    pub fn describe(&self, text: &mut String) {
        let Some(logic) = self.utilization.get("ICESTORM_LC") else {
            return;
        };
        writeln!(
            text,
            "nextpnr-ice40 placed and routed  logic cells {}/{}",
            logic.used, logic.available
        )
        .unwrap();
        if let Some(timing) = &self.timing {
            writeln!(
                text,
                "  {}  estimated routed Fmax {:.3} MHz  constraint {} MHz",
                timing.clock_net, timing.achieved_mhz, timing.constraint_mhz
            )
            .unwrap();
            for path in &timing.critical_paths {
                writeln!(
                    text,
                    "  {} → {}  {:.3} ns",
                    path.from, path.to, path.delay_ns
                )
                .unwrap();
            }
        } else {
            text.push_str("  No constrained Fmax reported by nextpnr.\n");
        }
    }
}
