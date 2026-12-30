use crate::{Result, device::Access};
use std::path::Path;
use syl_session::{
    AnalysisHost, ProjectConfig,
    instance::{Instance, InstanceMode, parse_parameters},
};
use syl_sim::{JitStepper, SignalId, SimDesign};
use syl_span::DiagnosticSeverity;

pub fn load(lab: &Path, cache: bool) -> Result<SimDesign> {
    let root = lab.canonicalize()?;
    let config = ProjectConfig::new()
        .with_workspace_root(root.clone())
        .with_search_roots(vec![], vec![root.clone()]);
    let mut host = AnalysisHost::with_config(config);
    let snapshot = host.load(&[root.join("cores/privileged/system.syl")])?;
    for d in snapshot
        .diagnostics()
        .iter()
        .chain(&snapshot.semantic_diagnostics())
    {
        if d.severity == DiagnosticSeverity::Error {
            return Err(d.to_string().into());
        }
    }
    let params = parse_parameters(&[
        format!("CACHE={cache}"),
        "EXT=false".into(),
        "F=false".into(),
        "D=false".into(),
    ])?;
    let instance = Instance::resolve(
        &snapshot,
        None,
        "cores.privileged.system.SystemCore",
        &params,
        InstanceMode::Concrete,
    )?;
    Ok(SimDesign::from_hwir(
        snapshot.hwir().ok_or("missing HWIR")?,
        instance.module(),
        instance.parameters(),
    )?)
}

// Resolve names only once. The port widths are SystemCore's public bus contract.
macro_rules! ports {
    ($($name:ident : $width:literal),*) => {
        pub struct Ports { $(pub $name: SignalId,)* }
        impl Ports {
            pub fn bind(design: &SimDesign) -> Result<Self> {
                let id = |name: &str, width: u32| {
                    design.top_ports().iter()
                        .find(|p| p.name == name && design.signals[p.signal.0].width == width)
                        .map(|p| p.signal)
                        .ok_or_else(|| format!("expected SystemCore port {name} of width {width}"))
                };
                Ok(Self { $($name: id(stringify!($name), $width)?,)* })
            }
        }
    };
}
ports!(
    boot:64, rst:1, ticks:64, irq:12, mem_ready:1, mem_retry:1, mem_rdata:64, mem_error:1,
    mem_valid:1, mem_store:1, mem_addr:64, mem_size:2, mem_wdata:64, retire:1, pc:64,
    insn:32, rd:5, data:64, mode:2, trap:1, reason:64, target:64, badaddr:64, satp:64, status:64
);

impl Ports {
    pub fn compile(&self, design: &SimDesign, phase: &str) -> Result<JitStepper> {
        Ok(match phase {
            "full" => JitStepper::new(design)?,
            "requests" => JitStepper::with_requests(
                design,
                &[
                    self.mem_valid,
                    self.mem_addr,
                    self.mem_size,
                    self.mem_store,
                    self.mem_wdata,
                ],
            )?,
            _ => return Err(format!("unknown phase {phase}").into()),
        })
    }

    #[inline]
    pub fn request(&self, s: &JitStepper) -> Result<Option<Access>> {
        if s.read(self.mem_valid)? == 0 {
            return Ok(None);
        }
        let store = s.read(self.mem_store)? != 0;
        let size = s.read(self.mem_size)?;
        if size > 3 {
            return Err(format!("invalid mem_size {size}").into());
        }
        Ok(Some(Access {
            store,
            addr: s.read(self.mem_addr)?,
            bytes: 1 << size,
            data: if store { s.read(self.mem_wdata)? } else { 0 },
        }))
    }
}
