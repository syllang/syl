//! Replay each directed trace on the native simulator and on the actual SV
//! output, including failures. No checker logic is translated to Rust or C++.
use std::{
    collections::BTreeMap,
    fmt::Write,
    fs,
    path::{Path, PathBuf},
    process::Command,
};
use syl_session::{AnalysisHost, ProjectConfig};
use syl_sim::{HwDirection, ParamValue, RuntimeError, SimDesign, Simulator, Value};

#[path = "support/simulation_dir_test.rs"]
mod simulation_dir;
use simulation_dir::{SimulationDir, run, tool_available};

#[path = "protocol_test/arbiter_test.rs"]
mod arbiter_test;
#[path = "protocol_test/axi_test.rs"]
mod axi_test;
#[path = "protocol_test/elastic_test.rs"]
mod elastic_test;
#[path = "protocol_test/fifo_test.rs"]
mod fifo_test;
#[path = "protocol_test/pipeline_formal_test.rs"]
mod pipeline_formal_test;
#[path = "protocol_test/pipeline_test.rs"]
mod pipeline_test;
#[path = "protocol_test/registered_map_test.rs"]
mod registered_map_test;
#[path = "protocol_test/stream_test.rs"]
mod stream_test;

fn std_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples/std")
        .canonicalize()
        .unwrap()
}

struct Probe {
    design: SimDesign,
    rtl: Option<SimulationDir>,
}

type Edge<'a> = &'a [(&'a str, u64)];

impl Probe {
    fn new(file: &str, top: &str) -> Self {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        Self::from_source(root.join("tests/protocol_test").join(file), top, &[])
    }

    fn from_source(source: PathBuf, top: &str, params: &[(&str, u64)]) -> Self {
        let std = std_root();
        let mut host = AnalysisHost::with_config(ProjectConfig::new().with_std_root(std.clone()));
        let snapshot = host.load(std::slice::from_ref(&source)).unwrap();
        assert!(
            snapshot.diagnostics().is_empty(),
            "{:?}",
            snapshot.diagnostics()
        );
        let bindings = params
            .iter()
            .map(|(key, value)| (key.to_string(), ParamValue::Nat(*value)))
            .collect();
        let design = SimDesign::from_hwir(snapshot.hwir().unwrap(), top, &bindings).unwrap();
        assert!(
            design
                .top_ports()
                .iter()
                .all(|p| design.signal(p.signal).width <= 64)
        );
        let rtl = tool_available("verilator").then(|| {
            let work = SimulationDir::new(top);
            run(
                Command::new(env!("CARGO_BIN_EXE_sylc"))
                    .current_dir(&work.0)
                    .args(["emit", "--std-root"])
                    .arg(std)
                    .arg(source)
                    .args(["--out", "design_test.sv"]),
                "sylc emit",
            );
            fs::write(work.0.join("bench_test.cpp"), bench(&design, top)).unwrap();
            run(
                Command::new("verilator")
                    .current_dir(&work.0)
                    .args([
                        "--cc",
                        "--exe",
                        "--build",
                        "-j",
                        "2",
                        "--sv",
                        "--top-module",
                        top,
                        "design_test.sv",
                        "bench_test.cpp",
                        "-o",
                        "probe",
                    ])
                    .args(params.iter().map(|(key, value)| format!("-G{key}={value}"))),
                "Verilator build",
            );
            work
        });
        if rtl.is_none() {
            eprintln!("SKIP {top} RTL replay, Verilator not installed");
        }
        Self { design, rtl }
    }

    // Reset once before each trace. Unlisted inputs are zero on that edge.
    // Listed outputs are expectations sampled just before the rising edge.
    // A negative trace must trigger the specified assertion on its last edge.
    fn check(&self, edges: &[Edge<'_>], fault: Option<&str>) {
        let mut sim = Simulator::new(&self.design);
        sim.drive_named("clk", Value::zero(1)).unwrap();
        let mut trace = String::new();
        let reset: Edge<'_> = &[("rst", 1)];
        for (index, edge) in std::iter::once(reset)
            .chain(edges.iter().copied())
            .enumerate()
        {
            let cycle = index + 1;
            let mut pins: BTreeMap<_, _> = edge.iter().copied().collect();
            assert_eq!(pins.len(), edge.len(), "duplicate pin on edge {cycle}");
            write!(trace, "{cycle} ").unwrap();
            for p in self
                .design
                .top_ports()
                .iter()
                .filter(|p| p.name != "clk" && p.direction == HwDirection::In)
            {
                let value = pins.remove(p.name.as_str()).unwrap_or_default();
                let width = self.design.signal(p.signal).width;
                assert!(width == 64 || value < (1 << width), "invalid {}", p.name);
                sim.drive(p.signal, Value::from_u64(width, value)).unwrap();
                write!(trace, "{value} ").unwrap();
            }
            sim.eval_comb().unwrap();
            for p in self
                .design
                .top_ports()
                .iter()
                .filter(|p| p.direction == HwDirection::Out)
            {
                let expected = pins.remove(p.name.as_str());
                if let Some(value) = expected {
                    assert_eq!(
                        sim.read(p.signal).as_u64(),
                        Some(value),
                        "edge {cycle} {}",
                        p.name
                    );
                }
                write!(
                    trace,
                    "{} {} ",
                    u8::from(expected.is_some()),
                    expected.unwrap_or_default()
                )
                .unwrap();
            }
            assert!(pins.is_empty(), "unrecognized pins {pins:?}");
            trace.push('\n');
            match (sim.tick("clk"), fault.filter(|_| index == edges.len())) {
                (Ok(()), None) => {}
                (Err(RuntimeError::Assertion(f)), Some(msg)) => {
                    assert_eq!(f.cycle, cycle as u64);
                    assert!(f.message.contains(msg), "{f}, expected {msg}");
                }
                (result, expected) => {
                    panic!("native edge {cycle}: {result:?}, expected {expected:?}")
                }
            }
        }
        if let Some(work) = &self.rtl {
            fs::write(work.0.join("trace_test"), trace).unwrap();
            let output = Command::new(work.0.join("obj_dir/probe"))
                .current_dir(&work.0)
                .output()
                .unwrap();
            let log = format!(
                "{}{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            let cycle = edges.len() + 1;
            if let Some(msg) = fault {
                assert_eq!(output.status.code(), Some(1), "{log}");
                assert!(
                    log.contains(msg) && log.contains(&format!("FAULT {cycle}\n")),
                    "{log}"
                );
            } else {
                assert!(
                    output.status.success() && log.contains(&format!("PASS {cycle}\n")),
                    "{log}"
                );
            }
        }
    }
}

fn bench(design: &SimDesign, top: &str) -> String {
    let mut body = String::new();
    for p in design
        .top_ports()
        .iter()
        .filter(|p| p.name != "clk" && p.direction == HwDirection::In)
    {
        writeln!(
            body,
            "if (!(trace >> value)) return 2; dut.{} = value;",
            p.name
        )
        .unwrap();
    }
    body.push_str("dut.clk = 0; dut.eval();\n");
    for p in design
        .top_ports()
        .iter()
        .filter(|p| p.direction == HwDirection::Out)
    {
        writeln!(body, "if (!(trace >> check >> value)) return 2; if (check && dut.{0} != value) {{ std::cerr << \"{0} mismatch on edge \" << edge; return 3; }}", p.name).unwrap();
    }
    format!(
        r#"#include "V{top}.h"
#include <fstream>
#include <iostream>
int main() {{
    VerilatedContext context;
    context.fatalOnError(false);
    V{top} dut(&context);
    std::ifstream trace("trace_test");
    unsigned long long value, edge = 0;
    bool check;
    while (trace >> edge) {{
        {body}
        dut.clk = 1; dut.eval();
        if (context.gotError()) {{
            std::cout << "FAULT " << edge << '\n';
            return 1;
        }}
    }}
    dut.final();
    std::cout << "PASS " << edge << '\n';
}}
"#
    )
}
