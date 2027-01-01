//! Host-driven simulation. Generated settle functions never run edge operations.
#[cfg(all(feature = "aot", target_os = "linux", target_pointer_width = "64"))]
mod aot;
#[cfg(all(feature = "aot", target_os = "linux", target_pointer_width = "64"))]
pub use aot::batch::{
    AotBatchBindingV1, AotBatchExitV1, AotBatchProgressV1, AotBatchTotalsV1,
};
#[cfg(feature = "jit-edgecut")]
mod edgecut;
mod reuse;
use super::*;
use crate::{HwDirection, SignalId, fast_cpu::kernel::FastOp};
use cranelift_module::FuncId;
use std::{collections::BTreeMap, path::Path};

type Phase = unsafe extern "C" fn(*mut u64) -> u64;

#[derive(Clone, Copy, PartialEq)]
enum Status {
    Dirty,
    #[cfg(all(feature = "aot", target_os = "linux", target_pointer_width = "64"))]
    InputDirty,
    #[cfg(all(feature = "aot", target_os = "linux", target_pointer_width = "64"))]
    SettledSame,
    #[cfg(all(feature = "aot", target_os = "linux", target_pointer_width = "64"))]
    RequestsSame,
    Requests,
    Settled,
}

const PORT_NONE: u8 = 0;
const PORT_IN: u8 = 1;
const PORT_OUT: u8 = 2;
const PORT_REQ: u8 = 4;
const PORT_CLK: u8 = 8;
#[cfg(all(feature = "aot", target_os = "linux", target_pointer_width = "64"))]
const PORT_ICO: u8 = 16;

#[derive(Clone, Copy)]
struct Port {
    base: usize,
    mask0: u64,
    top_mask: u64,
    limbs: usize,
    kind: u8,
}

impl Port {
    const EMPTY: Self = Self {
        base: 0,
        mask0: 0,
        top_mask: 0,
        limbs: 0,
        kind: PORT_NONE,
    };

    #[inline(always)]
    fn word(self, limb: usize) -> Result<(usize, u64), RuntimeError> {
        if limb == 0 {
            return Ok((self.base, self.mask0));
        }
        if limb >= self.limbs {
            return Err(invalid("port limb out of range"));
        }
        let mask = if limb + 1 == self.limbs {
            self.top_mask
        } else {
            u64::MAX
        };
        Ok((self.base + limb, mask))
    }
}

/// Independent compilation experiments. Default settings use the full schedule.
#[derive(Clone, Copy, Default, Debug)]
pub struct JitStepOptions {
    /// Cache the static request cone across feedback. Requires requests and no sparse plan.
    pub reuse: bool,
    /// Defer dirty non-request partitions until full settle. Requires sparse and requests.
    pub pending: bool,
    /// Collect partition activity for the pending schedule.
    pub count_pending: bool,
    /// Reuse partitions whose inputs have not changed.
    pub sparse: bool,
    /// Restrict change detection to live bits. Requires sparse evaluation.
    pub bits: bool,
    /// Branch around expensive arithmetic where legal.
    pub lazy: bool,
    /// Share identical pure expressions within a phase or partition.
    pub dedup: bool,
    /// Avoid redundant stores at the edge.
    pub writeback: bool,
    /// Instrument word arithmetic. This affects generated code and timing.
    pub count_arithmetic: bool,
}

/// Single-clock, synchronous two-state JIT with persistent state and host-driven ports.
///
/// Construction forces native compilation. Drive inputs, settle, and read outputs as
/// often as needed before each commit. The clock is managed by the simulator.
pub struct JitStepper {
    #[cfg(all(feature = "aot", target_os = "linux", target_pointer_width = "64"))]
    library: Option<aot::Library>,
    #[cfg(all(feature = "aot", target_os = "linux", target_pointer_width = "64"))]
    ico: Option<Phase>,
    #[cfg(all(feature = "aot", target_os = "linux", target_pointer_width = "64"))]
    batch: Option<aot::batch::BatchRunFn>,
    #[cfg(all(feature = "aot", target_os = "linux", target_pointer_width = "64"))]
    batch_binding: Option<aot::batch::ValidatedBinding>,
    #[cfg(all(feature = "aot", target_os = "linux", target_pointer_width = "64"))]
    batch_poisoned: bool,
    module: Option<JITModule>,
    requests: Option<Phase>,
    reuse: Option<reuse::Cache>,
    full: Phase,
    edge: Phase,
    bytes: usize,
    names: BTreeMap<String, SignalId>,
    ports: Vec<Port>,
    clock: Option<usize>,
    initial: Vec<(usize, u64)>,
    plane: Vec<u64>,
    prefix: usize,
    count_pending: bool,
    readable_mask: u8,
    status: Status,
    cycle: u64,
    failure: Option<(u64, AssertId)>,
}

impl Drop for JitStepper {
    fn drop(&mut self) {
        // SAFETY: no entry point escapes this object.
        if let Some(module) = self.module.take() {
            unsafe { module.free_memory() }
        }
    }
}

impl JitStepper {
    /// Compile full combinational evaluation for every settle.
    pub fn new(design: &SimDesign) -> Result<Self, RuntimeError> {
        Self::with_options(design, None, JitStepOptions::default())
    }

    /// Also compile a reduced settle for the given request outputs. All other
    /// outputs and edge inputs are computed by the subsequent full settle.
    pub fn with_requests(design: &SimDesign, outputs: &[SignalId]) -> Result<Self, RuntimeError> {
        Self::with_options(design, Some(outputs), JitStepOptions::default())
    }

    /// Compile with explicit experiments. With sparse evaluation alone, both settles
    /// use the same incremental schedule and cache. Request read limits still apply.
    pub fn with_options(
        d: &SimDesign,
        requests: Option<&[SignalId]>,
        options: JitStepOptions,
    ) -> Result<Self, RuntimeError> {
        Self::build(
            d,
            requests,
            options,
            None,
            #[cfg(all(feature = "aot", target_os = "linux", target_pointer_width = "64"))]
            None,
        )
    }

    #[cfg(all(feature = "aot", target_os = "linux", target_pointer_width = "64"))]
    /// Linux-only experiment. Compile and cache a host-native word program.
    ///
    /// # Safety
    /// The cache directory, its ancestors and contents must remain trusted.
    /// The host compiler, toolchain environment and generated shared libraries
    /// execute with the caller's privileges.
    pub unsafe fn with_aot(
        d: &SimDesign,
        requests: Option<&[SignalId]>,
        cache: &Path,
    ) -> Result<Self, RuntimeError> {
        Self::build(d, requests, JitStepOptions::default(), Some(cache), None)
    }

    #[cfg(all(feature = "aot", target_os = "linux", target_pointer_width = "64"))]
    /// Linux-only experiment. Compile and cache a host-native word program
    /// together with a fused multi-cycle board kernel (`syl_run_v1`).
    ///
    /// # Safety
    /// The cache directory, its ancestors and contents must remain trusted.
    /// The host compiler, toolchain environment and generated shared libraries
    /// execute with the caller's privileges.
    pub unsafe fn with_aot_batch(
        d: &SimDesign,
        cache: &Path,
        binding: AotBatchBindingV1,
    ) -> Result<Self, RuntimeError> {
        Self::build(
            d,
            None,
            JitStepOptions::default(),
            Some(cache),
            Some(binding),
        )
    }

    #[cfg(all(feature = "aot", target_os = "linux", target_pointer_width = "64"))]
    /// Returns true if this stepper includes a compiled fused multi-cycle batch kernel.
    pub fn has_aot_batch(&self) -> bool {
        self.batch.is_some()
    }

    fn build(
        d: &SimDesign,
        requests: Option<&[SignalId]>,
        options: JitStepOptions,
        _cache: Option<&Path>,
        #[cfg(all(feature = "aot", target_os = "linux", target_pointer_width = "64"))]
        batch_roles: Option<AotBatchBindingV1>,
    ) -> Result<Self, RuntimeError> {
        if options.reuse && (requests.is_none_or(|ports| ports.is_empty()) || options.sparse) {
            return Err(invalid(
                "request reuse requires selected outputs and a non-sparse schedule",
            ));
        }
        if options.pending && (!options.sparse || requests.is_none_or(|ports| ports.is_empty())) {
            return Err(invalid(
                "pending schedule requires sparse and selected request outputs",
            ));
        }
        if options.count_pending && !options.pending {
            return Err(invalid("pending counters require the pending schedule"));
        }
        if options.bits && !options.sparse {
            return Err(invalid("bit-level activation requires sparse evaluation"));
        }
        let prefix = if options.count_arithmetic { 4 } else { 0 };
        let p = FastProgram::new(d)?;
        let mut ports = vec![Port::EMPTY; d.signals.len()];
        let mut names = BTreeMap::new();
        let mut outputs = vec![0; p.slots];
        let mark = |live: &mut [u64], id: SignalId| {
            let (base, width) = p.signals[id.0];
            live[base..base + width.div_ceil(64) as usize].fill(u64::MAX);
        };
        for port in d.top_ports() {
            names.insert(port.name.clone(), port.signal);
            let (base, width) = p.signals[port.signal.0];
            let limbs = width.div_ceil(64) as usize;
            let mask0 = u64::MAX >> (64 - width.min(64));
            let top_bits = ((width - 1) % 64) + 1;
            let top_mask = u64::MAX >> (64 - top_bits);
            let kind = match port.direction {
                HwDirection::In if p.clock == Some(base) => PORT_CLK,
                HwDirection::In => PORT_IN,
                HwDirection::Out => PORT_OUT,
                _ => PORT_NONE,
            };
            ports[port.signal.0] = Port {
                base: prefix + base,
                mask0,
                top_mask,
                limbs,
                kind,
            };
            if port.direction == HwDirection::Out {
                mark(&mut outputs, port.signal);
            }
        }
        let mut request_words = vec![0; p.slots];
        for &id in requests.unwrap_or_default() {
            let Some(port) = ports.get_mut(id.0).filter(|p| p.kind != PORT_NONE) else {
                return Err(invalid("unknown request port"));
            };
            if port.kind & PORT_OUT == 0 {
                return Err(invalid("request must be an output"));
            }
            port.kind |= PORT_REQ;
            mark(&mut request_words, id);
        }
        let mut state = vec![0; p.slots];
        for reg in &d.regs {
            mark(&mut state, reg.signal);
        }
        for read in d.memories.iter().flat_map(|m| &m.sync_reads) {
            mark(&mut state, read.target.signal);
        }
        // The full settle must publish the edge's live-ins, including internal
        // wires. If a rising clock changes combinational logic, recompute the
        // edge cone at clock=1 instead. RAM reads/writes address the plane directly.
        let mut edge_inputs = state.clone();
        #[cfg(feature = "jit-edgecut")]
        let edge_ops = edgecut::plan(&p, &mut edge_inputs, &mut outputs);
        #[cfg(not(feature = "jit-edgecut"))]
        let edge_ops = if p.clock_used_in_comb {
            liveness::trace(p.comb.iter().chain(&p.edge), &mut edge_inputs)
        } else {
            let ops = liveness::trace(p.edge.iter(), &mut edge_inputs);
            for (output, &input) in outputs.iter_mut().zip(&edge_inputs) {
                *output |= input;
            }
            ops
        };
        // emit initializes unrequested live-ins to zero. The dedicated zero
        // slot is never an input, a RAM word, or a destination. Keeping it in
        // SSA as a literal also lets Cranelift fold generated index arithmetic.
        #[cfg(feature = "jit-const-zero")]
        {
            edge_inputs[p.zero_slot] = 0;
        }
        #[cfg(all(feature = "aot", target_os = "linux", target_pointer_width = "64"))]
        if let Some(cache) = _cache {
            validate_plane(&p)?;
            let batch_binding = batch_roles
                .as_ref()
                .map(|roles| aot::batch::validate_binding(d, &p, roles))
                .transpose()?;
            let program = aot::compile(
                cache,
                &p,
                requests.map(|_| request_words.as_slice()),
                &outputs,
                &edge_ops,
                &edge_inputs,
                &state,
                batch_binding.as_ref(),
            )?;
            for (sig_idx, &is_ico) in program.ico_signals.iter().enumerate() {
                if is_ico && ports[sig_idx].kind == PORT_IN {
                    ports[sig_idx].kind |= PORT_ICO;
                }
            }
            let mut sim = Self {
                library: Some(program.library),
                ico: program.ico,
                batch: program.batch,
                batch_binding,
                batch_poisoned: false,
                module: None,
                requests: program.requests,
                full: program.full,
                edge: program.edge,
                bytes: program.bytes,
                reuse: None,
                names,
                ports,
                clock: p.clock,
                initial: p.initial,
                // Only syl_full / syl_run_v1 can access the instance-private suffix.
                // Restart zeros the entire allocation before applying initializers.
                plane: vec![0; p.slots + program.memo_words],
                prefix: 0,
                count_pending: false,
                readable_mask: 0,
                status: Status::Dirty,
                cycle: 0,
                failure: None,
            };
            sim.restart();
            return Ok(sim);
        }
        let mut module = native_module(&p)?;
        let mut bytes = 0;
        let mut build = || {
            let reuse = options
                .reuse
                .then(|| {
                    reuse::compile(
                        &mut module,
                        &mut bytes,
                        &p,
                        &mut request_words,
                        &outputs,
                        options,
                    )
                })
                .transpose()?;
            let (req, full, extra) = if options.pending {
                let (req, full, extra) = sparse::emit_pending(
                    &mut module,
                    &mut bytes,
                    &p,
                    &outputs,
                    &request_words,
                    options,
                )?;
                if options.count_pending && extra < 6 {
                    return Err(invalid("missing partition counters"));
                }
                (Some(req), full, extra)
            } else if options.sparse {
                let (id, extra) =
                    sparse::emit_sparse(&mut module, &mut bytes, &p, &outputs, options)?;
                (requests.map(|_| id), id, extra)
            } else {
                let mut settle = |published: &[u64]| {
                    let mut inputs = published.to_vec();
                    let ops = liveness::trace(p.comb.iter(), &mut inputs);
                    #[cfg(feature = "jit-const-zero")]
                    {
                        inputs[p.zero_slot] = 0;
                    }
                    emit(
                        &mut module,
                        &mut bytes,
                        &ops,
                        &inputs,
                        published,
                        options,
                        false,
                    )
                };
                let req = requests.map(|_| settle(&request_words)).transpose()?;
                (req, settle(&outputs)?, 0)
            };
            let slots = p
                .slots
                .checked_add(extra)
                .filter(|&n| n <= i32::MAX as usize / 8)
                .ok_or_else(|| invalid("phase state exceeds native address displacement"))?;
            let edge = emit(
                &mut module,
                &mut bytes,
                &edge_ops,
                &edge_inputs,
                &state,
                options,
                true,
            )?;
            module.finalize_definitions().map_err(invalid)?;
            Ok((req, full, edge, slots, reuse))
        };
        let (req, full, edge, slots, reuse) = match build() {
            Ok(ids) => ids,
            Err(e) => {
                // SAFETY: no entry point has been published.
                unsafe { module.free_memory() }
                return Err(e);
            }
        };
        let phase = |id| {
            // SAFETY: emit uses the host ABI with one pointer argument and u64 result.
            unsafe { std::mem::transmute::<*const u8, Phase>(module.get_finalized_function(id)) }
        };
        let mut sim = Self {
            requests: req.map(phase),
            reuse: reuse.map(|(id, guard)| reuse::Cache {
                phase: phase(id),
                guard,
                pending: None,
                counts: (0, 0),
            }),
            full: phase(full),
            edge: phase(edge),
            #[cfg(all(feature = "aot", target_os = "linux", target_pointer_width = "64"))]
            library: None,
            #[cfg(all(feature = "aot", target_os = "linux", target_pointer_width = "64"))]
            ico: None,
            #[cfg(all(feature = "aot", target_os = "linux", target_pointer_width = "64"))]
            batch: None,
            #[cfg(all(feature = "aot", target_os = "linux", target_pointer_width = "64"))]
            batch_binding: None,
            #[cfg(all(feature = "aot", target_os = "linux", target_pointer_width = "64"))]
            batch_poisoned: false,
            module: Some(module),
            bytes,
            names,
            ports,
            clock: p.clock,
            initial: p.initial,
            plane: vec![0; slots + prefix],
            prefix,
            count_pending: options.count_pending,
            readable_mask: 0,
            status: Status::Dirty,
            cycle: 0,
            failure: None,
        };
        sim.restart();
        Ok(sim)
    }

    /// Restore zero-filled inputs, registers and RAM plus explicit RAM initializers.
    pub fn restart(&mut self) {
        self.plane.fill(0);
        for &(slot, value) in &self.initial {
            self.plane[self.prefix + slot] = value;
        }
        self.status = Status::Dirty;
        self.readable_mask = 0;
        if let Some(cache) = &mut self.reuse {
            cache.pending = None;
            cache.counts = (0, 0);
        }
        self.failure = None;
        self.cycle = 0;
        #[cfg(all(feature = "aot", target_os = "linux", target_pointer_width = "64"))]
        {
            self.batch_poisoned = false;
        }
    }

    /// Dynamic counts for multiply, high multiply, divide and remainder.
    /// All counters start at zero and stay zero when instrumentation is disabled.
    pub fn arithmetic_counts(&self) -> [u64; 4] {
        self.plane[..self.prefix].try_into().unwrap_or_default()
    }

    /// Counts of reused and invalidated request phases since restart.
    /// Full settles without a pending request do not affect either count.
    pub fn reuse_counts(&self) -> (u64, u64) {
        self.reuse.as_ref().map_or((0, 0), |cache| cache.counts)
    }

    /// Partition counts in order: total, request, indexed read, request runs,
    /// full runs, and full runs already evaluated since the last full settle.
    /// Returns zeros until the first settle or when instrumentation is disabled.
    pub fn pending_counts(&self) -> [u64; 6] {
        if self.count_pending {
            self.plane[self.plane.len() - 6..].try_into().unwrap()
        } else {
            [0; 6]
        }
    }

    pub fn backend(&self) -> &'static str {
        #[cfg(all(feature = "aot", target_os = "linux", target_pointer_width = "64"))]
        if self.library.is_some() {
            return "cpu-aot";
        }
        "cpu-jit"
    }

    /// Sum of JIT machine code sizes or the shared object's .text size for AOT.
    pub fn code_bytes(&self) -> usize {
        self.bytes
    }

    pub fn port(&self, name: &str) -> Result<SignalId, RuntimeError> {
        self.names
            .get(name)
            .copied()
            .ok_or_else(|| invalid(format!("unknown port {name}")))
    }

    #[inline(always)]
    fn lookup(&self, id: SignalId) -> Result<Port, RuntimeError> {
        let port = self.ports.get(id.0).copied().unwrap_or(Port::EMPTY);
        if port.kind == PORT_NONE {
            return Err(invalid("unknown port ID"));
        }
        Ok(port)
    }

    /// Drive the least significant word, leaving other words unchanged.
    #[inline(always)]
    pub fn drive(&mut self, id: SignalId, value: u64) -> Result<(), RuntimeError> {
        self.drive_word(id, 0, value)
    }

    /// Write one little-endian input limb. Unused high bits are masked.
    #[inline(always)]
    pub fn drive_word(
        &mut self,
        id: SignalId,
        limb: usize,
        value: u64,
    ) -> Result<(), RuntimeError> {
        #[cfg(all(feature = "aot", target_os = "linux", target_pointer_width = "64"))]
        if self.batch_poisoned {
            return Err(invalid("stepper poisoned after batch observer failure; restart required"));
        }
        let port = self.lookup(id)?;
        if port.kind & PORT_IN == 0 {
            return Err(invalid("expected a non-clock input"));
        }
        let (slot, mask) = port.word(limb)?;
        let value = value & mask;
        #[cfg(all(feature = "aot", target_os = "linux", target_pointer_width = "64"))]
        if self.library.is_some() {
            let word = &mut self.plane[slot];
            self.readable_mask = 0;
            if *word == value {
                self.status = match self.status {
                    Status::Settled | Status::SettledSame | Status::RequestsSame => {
                        Status::SettledSame
                    }
                    Status::Requests | Status::Dirty => Status::Dirty,
                    Status::InputDirty => Status::InputDirty,
                };
                return Ok(());
            }
            *word = value;
            self.status = if matches!(
                self.status,
                Status::Settled | Status::SettledSame | Status::RequestsSame | Status::InputDirty
            ) && port.kind & PORT_ICO != 0
            {
                Status::InputDirty
            } else {
                Status::Dirty
            };
            return Ok(());
        }
        let word = &mut self.plane[slot];
        if let Some(cache) = &mut self.reuse
            && cache.pending == Some(true)
            && (value ^ *word) & cache.guard[slot - self.prefix] != 0
        {
            cache.pending = Some(false);
        }
        *word = value;
        self.readable_mask = 0;
        self.status = Status::Dirty;
        Ok(())
    }

    #[inline(always)]
    fn run(&mut self, phase: Phase) -> u64 {
        // SAFETY: validate_plane checked static offsets, generated RAM accesses
        // guard dynamic indices, and the plane is exclusively owned for the call.
        // Instrumented code addresses four reserved words immediately before
        // the base pointer. Both regions are in the same allocation.
        unsafe { phase(self.plane.as_mut_ptr().add(self.prefix)) }
    }

    /// Evaluate the selected request cone, or all outputs with the default plan.
    pub fn settle_requests(&mut self) {
        if let Some(phase) = self.requests {
            #[cfg(all(feature = "aot", target_os = "linux", target_pointer_width = "64"))]
            if self.library.is_some()
                && matches!(
                    self.status,
                    Status::Settled | Status::SettledSame | Status::RequestsSame
                )
            {
                self.status = Status::RequestsSame;
                self.readable_mask = PORT_REQ;
                return;
            }
            self.run(phase);
            if let Some(cache) = &mut self.reuse {
                cache.pending = Some(true);
            }
            self.status = Status::Requests;
            self.readable_mask = PORT_REQ;
        } else {
            self.settle();
        }
    }

    /// Evaluate all outputs and prepare for commit at clock low.
    pub fn settle(&mut self) {
        #[cfg(all(feature = "aot", target_os = "linux", target_pointer_width = "64"))]
        if self.library.is_some() {
            match self.status {
                Status::Settled | Status::SettledSame | Status::RequestsSame => {
                    self.status = Status::Settled;
                    self.readable_mask = PORT_OUT;
                    return;
                }
                Status::InputDirty => {
                    self.run(self.ico.unwrap());
                    self.status = Status::Settled;
                    self.readable_mask = PORT_OUT;
                    return;
                }
                Status::Dirty | Status::Requests => {
                    self.run(self.full);
                    self.status = Status::Settled;
                    self.readable_mask = PORT_OUT;
                    return;
                }
            }
        }
        let mut phase = self.full;
        if let Some(cache) = &mut self.reuse
            && let Some(valid) = cache.pending.take()
        {
            if valid {
                phase = cache.phase;
                cache.counts.0 = cache.counts.0.saturating_add(1);
            } else {
                cache.counts.1 = cache.counts.1.saturating_add(1);
            }
        }
        self.run(phase);
        self.status = Status::Settled;
        self.readable_mask = PORT_OUT;
    }

    #[inline(always)]
    pub fn read(&self, id: SignalId) -> Result<u64, RuntimeError> {
        self.read_word(id, 0)
    }

    /// Read a settled output limb, least significant word first.
    #[inline(always)]
    pub fn read_word(&self, id: SignalId, limb: usize) -> Result<u64, RuntimeError> {
        #[cfg(all(feature = "aot", target_os = "linux", target_pointer_width = "64"))]
        if self.batch_poisoned {
            return Err(invalid("stepper poisoned after batch observer failure; restart required"));
        }
        let port = self.lookup(id)?;
        if port.kind & self.readable_mask == 0 {
            return Err(invalid("expected a settled output"));
        }
        let (slot, mask) = port.word(limb)?;
        Ok(self.plane[slot] & mask)
    }

    /// Apply one rising edge, record assertion failures and return the clock low.
    /// A new settle is required before observing the post-edge state.
    pub fn commit(&mut self) -> Result<(), RuntimeError> {
        #[cfg(all(feature = "aot", target_os = "linux", target_pointer_width = "64"))]
        if self.batch_poisoned {
            return Err(invalid("stepper poisoned after batch observer failure; restart required"));
        }
        if self.status != Status::Settled {
            return Err(invalid("commit requires full settle"));
        }
        let cycle = self
            .cycle
            .checked_add(1)
            .ok_or_else(|| invalid("cycle overflow"))?;
        if let Some(clk) = self.clock {
            self.plane[self.prefix + clk] = 1;
        }
        let failed = self.run(self.edge);
        if let Some(clk) = self.clock {
            self.plane[self.prefix + clk] = 0;
        }
        if failed != u64::MAX && self.failure.is_none() {
            self.failure = Some((cycle, AssertId(failed as usize)));
        }
        self.cycle = cycle;
        self.status = Status::Dirty;
        self.readable_mask = 0;
        Ok(())
    }

    /// Number of committed rising edges since construction or restart.
    pub fn cycle(&self) -> u64 {
        self.cycle
    }

    /// First failing edge (one-based) and lowest failing assertion ID on that edge.
    pub fn failure(&self) -> Option<(u64, AssertId)> {
        self.failure
    }

    #[cfg(all(feature = "aot", target_os = "linux", target_pointer_width = "64"))]
    /// Execute up to `budget` non-reset DRAM cycles inside the fused AOT C kernel.
    ///
    /// Leaves the stepper in `Dirty` state with `clock = 0` and last-driven inputs
    /// materialized in the plane whenever `progress.done > 0`.
    ///
    /// # Errors
    ///
    /// Returns an error if the stepper is poisoned or not in a clean `Dirty` AOT
    /// batch state, if `budget` or `ram.len()` violates protocol preconditions,
    /// or if `observer` returns `Err` (or panics).
    ///
    /// If `observer` fails on a cycle, DRAM writes for that cycle may already
    /// have occurred. On observer failure the stepper is marked poisoned and
    /// rejects all subsequent operations until [`Self::restart`] is called;
    /// callers must also discard or reset their external `ram` buffer and
    /// `totals`.
    pub fn run_batch_v1(
        &mut self,
        ram: &mut [u8],
        totals: &mut AotBatchTotalsV1,
        compare: u64,
        budget: u64,
        observer: Option<&mut dyn FnMut(&[u64], bool) -> std::io::Result<()>>,
    ) -> Result<AotBatchProgressV1, RuntimeError> {
        use std::ffi::c_void;
        if self.batch_poisoned {
            return Err(invalid(
                "stepper poisoned after batch observer failure; restart required",
            ));
        }
        let (Some(run), Some(binding)) = (self.batch, self.batch_binding) else {
            return Err(invalid("stepper was not built with with_aot_batch"));
        };
        if self.library.is_none()
            || self.prefix != 0
            || self.requests.is_some()
            || self.reuse.is_some()
            || self.status != Status::Dirty
            || self.readable_mask != 0
            || self.failure.is_some()
        {
            return Err(invalid("batch run requires clean Dirty AOT full stepper"));
        }
        if budget == 0
            || budget > 65536 - (self.cycle & 65535)
            || self.cycle.checked_add(budget).is_none()
            || ram.len() as u64 != binding.dram_len
        {
            return Err(invalid("invalid batch budget or RAM length"));
        }
        if self.plane[binding.clk] != 0
            || self.plane[binding.boot] != binding.dram_base
            || self.plane[binding.mem_ready] != 1
            || self.plane[binding.mem_retry] != 0
        {
            return Err(invalid("batch plane protocol inputs mismatch"));
        }

        let mut io = [0u64; aot::batch::IO_WORDS];
        io[0] = aot::batch::ABI_VERSION;
        io[1] = aot::batch::IO_BYTES;
        io[2] = self.cycle;
        io[4] = compare;
        io[5] = totals.checksum;
        io[6] = totals.bus;
        io[7] = totals.writes;
        io[8] = totals.retired;
        io[9] = totals.traps;
        for (mode, entry) in totals.first_retire.iter().enumerate() {
            if let Some((cycle, pc, insn)) = *entry {
                io[10] |= 1u64 << mode;
                io[11 + 3 * mode] = cycle;
                io[12 + 3 * mode] = pc;
                io[13 + 3 * mode] = insn;
            }
        }
        io[23] = u64::MAX;

        struct ObserverCtx<'a> {
            cb: &'a mut dyn FnMut(&[u64], bool) -> std::io::Result<()>,
            error: Option<String>,
        }

        unsafe extern "C" fn trampoline(
            ctx: *mut c_void,
            ptr: *const u64,
            n: u32,
            save: u32,
        ) -> u32 {
            if !matches!(n, 4 | 7 | 8) || ctx.is_null() || ptr.is_null() {
                return 1;
            }
            let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                // SAFETY: ctx points to live ObserverCtx for the synchronous FFI call;
                // ptr points to a stack packet of `n` u64 words.
                let state = unsafe { &mut *ctx.cast::<ObserverCtx<'_>>() };
                let words = unsafe { std::slice::from_raw_parts(ptr, n as usize) };
                match (state.cb)(words, save != 0) {
                    Ok(()) => 0u32,
                    Err(e) => {
                        state.error = Some(e.to_string());
                        1u32
                    }
                }
            }));
            match res {
                Ok(code) => code,
                Err(_) => {
                    // SAFETY: ctx is valid and non-null.
                    let state = unsafe { &mut *ctx.cast::<ObserverCtx<'_>>() };
                    state.error = Some("batch observer panicked".to_owned());
                    1u32
                }
            }
        }

        let mut obs_state;
        let (sink, ctx): (Option<aot::batch::EventFn>, *mut c_void) = if let Some(cb) = observer {
            obs_state = ObserverCtx { cb, error: None };
            (
                Some(trampoline as aot::batch::EventFn),
                std::ptr::from_mut(&mut obs_state).cast::<c_void>(),
            )
        } else {
            (None, std::ptr::null_mut())
        };

        // SAFETY: `self.plane`, `ram`, and `io` are disjoint exclusively-owned buffers;
        // `library` outlives `run`; `sink` and `ctx` remain valid for the synchronous call.
        let rc = unsafe {
            run(
                self.plane.as_mut_ptr(),
                ram.as_mut_ptr(),
                ram.len() as u64,
                io.as_mut_ptr(),
                budget,
                sink,
                ctx,
            )
        };

        self.status = Status::Dirty;
        self.readable_mask = 0;

        if rc == 6 {
            return Err(invalid("batch kernel rejected ABI or plane preconditions"));
        }
        let done = io[3];
        if done > budget || rc > 5 {
            return Err(invalid(format!(
                "batch kernel returned invalid progress rc={rc} done={done} budget={budget}"
            )));
        }
        self.cycle = self
            .cycle
            .checked_add(done)
            .ok_or_else(|| invalid("cycle overflow"))?;

        if rc == 5 {
            self.batch_poisoned = true;
            let detail = if !ctx.is_null() {
                // SAFETY: ctx still points to `obs_state` on this stack frame.
                unsafe { (*ctx.cast::<ObserverCtx<'_>>()).error.take() }
            } else {
                None
            };
            return Err(invalid(format!(
                "batch observer failed: {}",
                detail.unwrap_or_else(|| "unknown error".to_owned())
            )));
        }

        totals.checksum = io[5];
        totals.bus = io[6];
        totals.writes = io[7];
        totals.retired = io[8];
        totals.traps = io[9];
        for mode in 0..4 {
            if io[10] & (1u64 << mode) != 0 {
                totals.first_retire[mode] =
                    Some((io[11 + 3 * mode], io[12 + 3 * mode], io[13 + 3 * mode]));
            }
        }

        let exit = match rc {
            0 => AotBatchExitV1::Budget,
            1 => AotBatchExitV1::SlowBefore,
            2 => AotBatchExitV1::RequestChanged {
                before: io[27..32].try_into().unwrap(),
                after: io[32..37].try_into().unwrap(),
            },
            3 => {
                let id = AssertId(io[23] as usize);
                self.failure = Some((self.cycle, id));
                AotBatchExitV1::AssertionFailed {
                    cycle: self.cycle,
                    id,
                }
            }
            4 => AotBatchExitV1::Chunk,
            _ => unreachable!(),
        };

        Ok(AotBatchProgressV1 {
            done,
            exit,
            last_ticks: io[39],
            last_irq: io[24],
            last_rdata: io[37],
            last_error: io[38] != 0,
        })
    }
}

pub(super) fn execute(
    frame: &mut Frame<'_, '_>,
    ops: &[FastOp],
    outputs: &[u64],
    options: JitStepOptions,
) {
    let shared;
    let ops = if options.dedup {
        shared = layout::dedup(ops, outputs);
        &shared[..]
    } else {
        ops
    };
    if options.lazy || options.count_arithmetic {
        lazy::execute(frame, ops, outputs, options);
    } else {
        frame.execute(ops);
    }
}

fn emit(
    module: &mut JITModule,
    bytes: &mut usize,
    ops: &[FastOp],
    inputs: &[u64],
    outputs: &[u64],
    options: JitStepOptions,
    edge: bool,
) -> Result<FuncId, RuntimeError> {
    let mut ctx = module.make_context();
    ctx.func.signature = module.make_signature();
    ctx.func.signature.params.push(AbiParam::new(I64));
    ctx.func.signature.returns.push(AbiParam::new(I64));
    let id = module
        .declare_anonymous_function(&ctx.func.signature)
        .map_err(invalid)?;
    let mut context = FunctionBuilderContext::new();
    let mut b = FunctionBuilder::new(&mut ctx.func, &mut context);
    let entry = b.create_block();
    b.append_block_params_for_function_params(entry);
    b.switch_to_block(entry);
    let plane = b.block_params(entry)[0];
    let zero = b.ins().iconst(I64, 0);
    let failed = b.ins().iconst(I64, -1);
    let mut values = vec![zero; inputs.len()];
    for (s, &live) in inputs.iter().enumerate() {
        if live != 0 {
            values[s] = b.ins().load(I64, MemFlags::trusted(), plane, offset(s));
        }
    }
    let old = (edge && options.writeback).then(|| values.clone());
    let mut frame = Frame {
        b: &mut b,
        values,
        plane,
        failed,
    };
    execute(&mut frame, ops, outputs, options);
    let mut stored = vec![false; outputs.len()];
    for slot in ops.iter().filter_map(|op| op.dst()) {
        if outputs[slot] != 0 && !stored[slot] {
            if let Some(original) = &old {
                layout::store(
                    &mut frame,
                    slot,
                    (inputs[slot] != 0).then_some(original[slot]),
                );
            } else {
                frame.store(slot, frame.read(slot));
            }
            stored[slot] = true;
        }
    }
    frame.b.ins().return_(&[frame.failed]);
    b.seal_all_blocks();
    b.finalize();
    module.define_function(id, &mut ctx).map_err(invalid)?;
    #[cfg(feature = "jit-edgecut-stats")]
    eprintln!(
        "edge={edge} ops={} code_bytes={}",
        ops.len(),
        ctx.compiled_code().unwrap().code_buffer().len()
    );
    *bytes += ctx.compiled_code().unwrap().code_buffer().len();
    Ok(id)
}
