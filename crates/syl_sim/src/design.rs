use std::{collections::BTreeMap, sync::Arc};
use syl_elab::ElaborationOutput;
use syl_hw::{
    HwBinaryOp, HwDirection, HwOrigin, HwResetMode, HwResetPolarity, HwSelectMode, HwUnaryOp,
};
use syl_span::Span;

macro_rules! ids {
    ($($name:ident),+) => {$(
        #[doc = "Dense index in the corresponding arena of this concrete design."]
        #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub struct $name(pub usize);
    )+}
}
ids!(
    InstanceId, SignalId, RegId, MemId, AssertId, DomainId, ResetId, TemplateId, CombId
);

pub use syl_elab::specialization::ParamValue;

#[derive(Clone, Debug)]
pub struct SourceLocation {
    pub instance: InstanceId,
    pub path: String,
    pub name: String,
    pub origin: HwOrigin,
}

impl SourceLocation {
    pub fn span(&self) -> Span {
        Span::new_in(
            self.origin.source(),
            self.origin.span_start(),
            self.origin.span_end(),
        )
    }
}

#[derive(Clone, Debug)]
pub struct SimSignal {
    /// Parent net of a connected inout port. Reads and drives use this target.
    pub alias: Option<SimTarget>,
    pub source: SourceLocation,
    pub width: u32,
}

#[derive(Clone, Debug)]
pub struct SimPort {
    pub signal: SignalId,
    pub direction: HwDirection,
    /// The physical port name, including interface flattening.
    pub name: String,
}

#[derive(Clone, Debug)]
pub struct SimInstance {
    pub source: SourceLocation,
    pub parent: Option<InstanceId>,
    pub template: TemplateId,
    pub ports: Vec<SimPort>,
}

/// Instances of one canonical module with identical evaluated parameter bindings.
#[derive(Clone, Debug)]
pub struct InstanceFamily {
    /// Canonical Syl path, or a single emitted name if the HWIR has no path.
    pub module: Vec<String>,
    pub parameters: BTreeMap<String, ParamValue>,
    pub members: Vec<InstanceId>,
}

#[derive(Clone, Debug)]
pub struct ClockDomain {
    pub signal: SignalId,
    pub name: Option<String>,
}

#[derive(Clone, Debug)]
pub struct ResetDomain {
    pub signal: SignalId,
    pub name: Option<String>,
    pub mode: HwResetMode,
    pub polarity: HwResetPolarity,
}

/// A part index counts words of the given width (a bit index has width one).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Selector {
    Slice { high: u32, low: u32 },
    Index { index: Box<SimExpr>, width: u32 },
}

impl Selector {
    pub(crate) fn width(&self) -> u32 {
        match self {
            Self::Slice { high, low } => high - low + 1,
            Self::Index { width, .. } => *width,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SimTarget {
    pub signal: SignalId,
    pub selectors: Vec<Selector>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SimExpr {
    Read(SimTarget),
    Int(u64),
    Bool(bool),
    HighZ,
    Zero,
    /// A bit offset and a statically known width, like SV [base +: width].
    PartSelect {
        value: Box<SimExpr>,
        base: Box<SimExpr>,
        width: u32,
    },
    Resize {
        width: u32,
        expr: Box<SimExpr>,
    },
    Unary {
        op: HwUnaryOp,
        expr: Box<SimExpr>,
    },
    Binary {
        op: HwBinaryOp,
        left: Box<SimExpr>,
        right: Box<SimExpr>,
    },
    Mux {
        cond: Box<SimExpr>,
        then_value: Box<SimExpr>,
        else_value: Box<SimExpr>,
    },
    Select {
        mode: HwSelectMode,
        arms: Vec<(SimExpr, SimExpr)>,
        default: Box<SimExpr>,
    },
    Concat(Vec<SimExpr>),
    Project {
        value: Box<SimExpr>,
        selector: Selector,
    },
    MemoryRead {
        memory: MemId,
        port: usize,
    },
}

#[derive(Clone, Debug)]
pub struct CombAssign {
    pub span: Span,
    pub target: SimTarget,
    pub value: SimExpr,
}

#[derive(Clone, Debug)]
pub struct SimReg {
    pub source: SourceLocation,
    pub signal: SignalId,
    pub width: u32,
    pub clock: DomainId,
    pub reset: Option<(ResetId, SimExpr)>,
    pub next: SimExpr,
    pub next_span: Span,
}

#[derive(Clone, Debug)]
pub struct MemWritePort {
    pub mask: Option<(SimExpr, u32)>,
    pub clock: DomainId,
    pub enable: SimExpr,
    pub address: SimExpr,
    pub data: SimExpr,
}
#[derive(Clone, Debug)]
pub struct MemSyncReadPort {
    pub clock: DomainId,
    pub enable: SimExpr,
    pub address: SimExpr,
    pub target: SimTarget,
}
#[derive(Clone, Debug)]
pub struct MemCombReadPort {
    pub address: SimExpr,
}

#[derive(Clone, Debug)]
pub struct SimMem {
    pub init_file: Option<String>,
    pub initial: BTreeMap<u32, crate::Value>,
    pub source: SourceLocation,
    pub width: u32,
    pub depth: u32,
    pub writes: Vec<MemWritePort>,
    pub sync_reads: Vec<MemSyncReadPort>,
    pub comb_reads: Vec<MemCombReadPort>,
}

#[derive(Clone, Debug)]
pub struct SimAssert {
    pub source: SourceLocation,
    pub clock: DomainId,
    pub reset_mask: Option<ResetId>,
    pub condition: SimExpr,
    pub message: Vec<syl_hw::FormatPiece<SimExpr, u32>>,
}

#[derive(Clone, Debug)]
pub struct SimLog {
    pub source: SourceLocation,
    pub clock: DomainId,
    /// Combined reset-deasserted and user-enable predicate.
    pub trigger: SimExpr,
    pub message: Vec<syl_hw::FormatPiece<SimExpr, u32>>,
}

#[derive(Clone, Debug)]
pub struct SimExternInstance {
    /// Formal clock ports whose transitions sample model inputs as a group.
    pub clocks: Vec<SignalId>,
    pub instance: InstanceId,
    /// Concrete external formal signals and their parent-side expressions.
    pub connections: Vec<(SignalId, SimExpr)>,
}

#[derive(Debug, thiserror::Error)]
pub enum SimError {
    #[error("elaboration failed: {0}")]
    Elaboration(String),
    #[error("invalid simulation design: {0}")]
    Invalid(String),
    #[error("combinational cycle through {chain:?}")]
    CombinationalCycle {
        /// Closed dependency walk in signal path order.
        chain: Vec<String>,
        span: Span,
        /// Every assignment target in the strongly connected component.
        members: Vec<String>,
    },
}

/// Specialization failure or a failure reading a declared memory image.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum SimLoadError {
    #[error(transparent)]
    Design(#[from] SimError),
    #[error("memory image {declared:?}: {message}")]
    Image {
        /// The literal path from `@mem_init_file`, before any redirection.
        declared: String,
        span: Span,
        message: String,
    },
}

impl From<SimLoadError> for SimError {
    fn from(error: SimLoadError) -> Self {
        match error {
            SimLoadError::Design(error) => error,
            SimLoadError::Image { message, .. } => Self::Invalid(message),
        }
    }
}

fn read_image(path: &str) -> Result<Arc<str>, String> {
    std::fs::read_to_string(path)
        .map(Arc::from)
        .map_err(|e| format!("cannot read {path}: {e}"))
}

/// One unrolled lexical generate scope, independent of any HDL printer.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum GenerateScope {
    Conditional {
        label: String,
        then_branch: bool,
    },
    Iteration {
        label: String,
        variable: String,
        index: u64,
    },
}

/// A physical HWIR declaration in a module, before backend name formatting.
/// The scopes are ordered outermost first and retain concrete loop indices.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct PhysicalBinding {
    pub name: String,
    pub scopes: Vec<GenerateScope>,
}

/// Optional cross-probe metadata. These tables parallel the concrete design's
/// instance and signal arenas. No name inference from user paths is required.
#[derive(Default, Debug)]
#[non_exhaustive]
pub struct PhysicalBindings {
    /// Instance declarations in the parent module. Entry zero names the top.
    pub instances: Vec<PhysicalBinding>,
    /// Port or signal declaration in its owning module.
    pub signals: Vec<PhysicalBinding>,
}

/// Concrete simulation graph for one parameterized top.
///
/// Native specialization accepts up to 512 nested instances including the top.
/// It also limits total expansion work to one million units, counting instances,
/// path storage, ports, hardware items and bindings copied into generated scopes.
/// Exceeding either limit returns [`SimError::Invalid`] before simulation.
#[derive(Default, Debug)]
pub struct SimDesign {
    /// Instance zero is the top. IDs index these vectors directly.
    pub instances: Vec<SimInstance>,
    pub families: Vec<InstanceFamily>,
    pub signals: Vec<SimSignal>,
    pub regs: Vec<SimReg>,
    pub memories: Vec<SimMem>,
    pub assertions: Vec<SimAssert>,
    pub logs: Vec<SimLog>,
    pub clocks: Vec<ClockDomain>,
    pub resets: Vec<ResetDomain>,
    pub externs: Vec<SimExternInstance>,
    pub comb: Vec<CombAssign>,
    pub comb_eval_order: Vec<CombId>,
    /// Extern evaluations inserted before the given index in comb_eval_order.
    pub extern_slots: Vec<(usize, InstanceId)>,
}

impl SimDesign {
    pub fn lower(
        output: &ElaborationOutput,
        top: &str,
        parameters: &BTreeMap<String, ParamValue>,
    ) -> Result<Self, SimError> {
        let hw = output
            .hwir()
            .ok_or_else(|| SimError::Elaboration(format!("{:?}", output.diagnostics())))?;
        Self::from_hwir(hw, top, parameters)
    }

    pub fn from_hwir(
        hw: &syl_hw::ParametricHwDesign,
        top: &str,
        parameters: &BTreeMap<String, ParamValue>,
    ) -> Result<Self, SimError> {
        Self::from_hwir_with_images(hw, top, parameters, read_image).map_err(Into::into)
    }

    /// Specialize using the supplied image reader instead of accessing the filesystem.
    /// Only instantiated memories request images. The same declaration may occur at
    /// several widths, each checked independently against the supplied contents.
    pub fn from_hwir_with_images(
        hw: &syl_hw::ParametricHwDesign,
        top: &str,
        parameters: &BTreeMap<String, ParamValue>,
        load: impl FnMut(&str) -> Result<Arc<str>, String>,
    ) -> Result<Self, SimLoadError> {
        crate::lower::concretize(hw, top, parameters, None)?.initialize_images(load)
    }

    /// Specialize a design and retain the HWIR names needed to join emitted
    /// declarations to individual loop iterations, ports and in-place signals.
    pub fn from_hwir_with_bindings(
        hw: &syl_hw::ParametricHwDesign,
        top: &str,
        parameters: &BTreeMap<String, ParamValue>,
    ) -> Result<(Self, PhysicalBindings), SimError> {
        Self::from_hwir_with_bindings_and_images(hw, top, parameters, read_image)
            .map_err(Into::into)
    }

    /// Like [`Self::from_hwir_with_images`], retaining physical bindings for RTL traces.
    pub fn from_hwir_with_bindings_and_images(
        hw: &syl_hw::ParametricHwDesign,
        top: &str,
        parameters: &BTreeMap<String, ParamValue>,
        load: impl FnMut(&str) -> Result<Arc<str>, String>,
    ) -> Result<(Self, PhysicalBindings), SimLoadError> {
        let mut bindings = PhysicalBindings::default();
        let design = crate::lower::concretize(hw, top, parameters, Some(&mut bindings))?
            .initialize_images(load)?;
        Ok((design, bindings))
    }

    pub fn signal(&self, id: SignalId) -> &SimSignal {
        &self.signals[id.0]
    }
    pub fn register(&self, id: RegId) -> &SimReg {
        &self.regs[id.0]
    }
    pub fn assertion(&self, id: AssertId) -> &SimAssert {
        &self.assertions[id.0]
    }
    /// Canonical module specializations and their concrete instance members.
    pub fn instance_families(&self) -> &[InstanceFamily] {
        &self.families
    }
    pub fn top_ports(&self) -> &[SimPort] {
        self.instances
            .first()
            .map_or(&[], |instance| instance.ports.as_slice())
    }
}
