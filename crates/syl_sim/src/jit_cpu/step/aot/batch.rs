//! General `FastOp` SSA single-pass request-response cut, comb->edge SSA fusion,
//! and multi-cycle C kernel (`syl_run_v1`) planner & code generator.
use super::{FastOp as Op, RuntimeError, edge_opt, emit};
#[cfg(any(feature = "aot-cone", feature = "aot-prefix"))]
use super::cone;
use crate::{AssertId, FastProgram, HwDirection, SignalId, SimDesign};
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::c_void,
    fmt::Write,
};

#[cfg(test)]
#[path = "batch/tests.rs"]
mod tests;

/// Synchronous event observer callback passed across the private C ABI.
pub(in super::super) type EventFn =
    unsafe extern "C" fn(*mut c_void, *const u64, u32, u32) -> u32;

/// Compiled `syl_run_v1` entry point signature.
pub(in super::super) type BatchRunFn = unsafe extern "C" fn(
    *mut u64,
    *mut u8,
    u64,
    *mut u64,
    u64,
    Option<EventFn>,
    *mut c_void,
) -> u32;

pub(in super::super) const ABI_VERSION: u64 = 1;
pub(in super::super) const IO_WORDS: usize = 40;
pub(in super::super) const IO_BYTES: u64 = (IO_WORDS * size_of::<u64>()) as u64;

/// Verified port roles and board protocol constants for fused multi-cycle AOT execution.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AotBatchBindingV1 {
    pub clk: SignalId,
    pub rst: SignalId,
    pub boot: SignalId,
    pub ticks: SignalId,
    pub irq: SignalId,
    pub mem_ready: SignalId,
    pub mem_retry: SignalId,
    pub mem_rdata: SignalId,
    pub mem_error: SignalId,
    pub mem_valid: SignalId,
    pub mem_store: SignalId,
    pub mem_addr: SignalId,
    pub mem_size: SignalId,
    pub mem_wdata: SignalId,
    pub retire: SignalId,
    pub pc: SignalId,
    pub insn: SignalId,
    pub rd: SignalId,
    pub data: SignalId,
    pub mode: SignalId,
    pub trap: SignalId,
    pub dram_base: u64,
    pub dram_len: u64,
    pub reset_cycles: u64,
    pub ticks_div: u64,
    pub timer_irq_mask: u64,
}

/// Absolute running totals carried across fused batch spans.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct AotBatchTotalsV1 {
    pub checksum: u64,
    pub bus: u64,
    pub writes: u64,
    pub retired: u64,
    pub traps: u64,
    pub first_retire: [Option<(u64, u64, u64)>; 4],
}

/// Termination reason returned by `JitStepper::run_batch_v1`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AotBatchExitV1 {
    Budget,
    Chunk,
    SlowBefore,
    RequestChanged { before: [u64; 5], after: [u64; 5] },
    AssertionFailed { cycle: u64, id: AssertId },
}

/// Progress and last-driven input state reported by `JitStepper::run_batch_v1`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AotBatchProgressV1 {
    pub done: u64,
    pub exit: AotBatchExitV1,
    pub last_ticks: u64,
    pub last_irq: u64,
    pub last_rdata: u64,
    pub last_error: bool,
}

#[derive(Clone, Copy, Debug)]
pub(in super::super) struct ValidatedBinding {
    pub(in super::super) clk: usize,
    pub(in super::super) rst: usize,
    pub(in super::super) boot: usize,
    pub(in super::super) ticks: usize,
    pub(in super::super) irq: usize,
    pub(in super::super) mem_ready: usize,
    pub(in super::super) mem_retry: usize,
    pub(in super::super) mem_rdata: usize,
    pub(in super::super) mem_error: usize,
    pub(in super::super) mem_valid: usize,
    pub(in super::super) mem_store: usize,
    pub(in super::super) mem_addr: usize,
    pub(in super::super) mem_size: usize,
    pub(in super::super) mem_wdata: usize,
    pub(in super::super) retire: usize,
    pub(in super::super) pc: usize,
    pub(in super::super) insn: usize,
    pub(in super::super) rd: usize,
    pub(in super::super) data: usize,
    pub(in super::super) mode: usize,
    pub(in super::super) trap: usize,
    pub(in super::super) dram_base: u64,
    pub(in super::super) dram_len: u64,
    pub(in super::super) reset_cycles: u64,
    pub(in super::super) ticks_div: u64,
    pub(in super::super) timer_irq_mask: u64,
}

impl ValidatedBinding {
    fn all_input_slots(&self) -> [usize; 9] {
        [
            self.clk,
            self.rst,
            self.boot,
            self.ticks,
            self.irq,
            self.mem_ready,
            self.mem_retry,
            self.mem_rdata,
            self.mem_error,
        ]
    }

    fn driven_input_slots(&self) -> [usize; 5] {
        [
            self.rst,
            self.ticks,
            self.irq,
            self.mem_rdata,
            self.mem_error,
        ]
    }

    fn request_slots(&self) -> [usize; 5] {
        [
            self.mem_valid,
            self.mem_store,
            self.mem_addr,
            self.mem_size,
            self.mem_wdata,
        ]
    }

    fn observe_slots(&self) -> [usize; 7] {
        [
            self.retire,
            self.pc,
            self.insn,
            self.rd,
            self.data,
            self.mode,
            self.trap,
        ]
    }
}

fn reject(msg: impl std::fmt::Display) -> RuntimeError {
    RuntimeError::Invalid(format!("cpu-aot batch: {msg}"))
}

pub(in super::super) fn validate_binding(
    d: &SimDesign,
    p: &FastProgram,
    roles: &AotBatchBindingV1,
) -> Result<ValidatedBinding, RuntimeError> {
    if roles.dram_len < 8 || roles.dram_len > isize::MAX as u64 {
        return Err(reject("dram_len must be in 8..=isize::MAX"));
    }
    if roles.ticks_div == 0 {
        return Err(reject("ticks_div must be non-zero"));
    }
    if roles.timer_irq_mask > 0xfff {
        return Err(reject("timer_irq_mask exceeds 12-bit irq port"));
    }
    let Some(clk_slot) = p.clock else {
        return Err(reject("design has no top-level clock"));
    };

    let mut top_in_count = 0usize;
    let mut port_map: BTreeMap<SignalId, (HwDirection, usize, u32)> = BTreeMap::new();
    for port in d.top_ports() {
        let (base, width) = *p
            .signals
            .get(port.signal.0)
            .ok_or_else(|| reject("port signal out of range"))?;
        if port.direction == HwDirection::In {
            top_in_count += 1;
        }
        if port_map
            .insert(port.signal, (port.direction, base, width))
            .is_some()
        {
            return Err(reject("duplicate top-level port signal"));
        }
    }

    let mut used_slots = BTreeSet::new();
    let mut check_port = |name: &str,
                          id: SignalId,
                          dir: HwDirection,
                          expected_width: u32|
     -> Result<usize, RuntimeError> {
        let Some(&(actual_dir, base, width)) = port_map.get(&id) else {
            return Err(reject(format!("port {name} ({id:?}) is not a top port")));
        };
        if actual_dir != dir {
            return Err(reject(format!(
                "port {name} direction mismatch: expected {dir:?}, got {actual_dir:?}"
            )));
        }
        if width != expected_width {
            return Err(reject(format!(
                "port {name} width mismatch: expected {expected_width}, got {width}"
            )));
        }
        if width > 64 || base >= p.slots {
            return Err(reject(format!("port {name} is not a valid single-limb slot")));
        }
        if !used_slots.insert(base) {
            return Err(reject(format!("port {name} aliases another bound slot")));
        }
        Ok(base)
    };

    let clk = check_port("clk", roles.clk, HwDirection::In, 1)?;
    if clk != clk_slot {
        return Err(reject("clk binding does not match design clock"));
    }
    let rst = check_port("rst", roles.rst, HwDirection::In, 1)?;
    let boot = check_port("boot", roles.boot, HwDirection::In, 64)?;
    let ticks = check_port("ticks", roles.ticks, HwDirection::In, 64)?;
    let irq = check_port("irq", roles.irq, HwDirection::In, 12)?;
    let mem_ready = check_port("mem_ready", roles.mem_ready, HwDirection::In, 1)?;
    let mem_retry = check_port("mem_retry", roles.mem_retry, HwDirection::In, 1)?;
    let mem_rdata = check_port("mem_rdata", roles.mem_rdata, HwDirection::In, 64)?;
    let mem_error = check_port("mem_error", roles.mem_error, HwDirection::In, 1)?;
    if top_in_count != 9 {
        return Err(reject(format!(
            "extra undriven top-level inputs ({top_in_count} != 9)"
        )));
    }

    let mem_valid = check_port("mem_valid", roles.mem_valid, HwDirection::Out, 1)?;
    let mem_store = check_port("mem_store", roles.mem_store, HwDirection::Out, 1)?;
    let mem_addr = check_port("mem_addr", roles.mem_addr, HwDirection::Out, 64)?;
    let mem_size = check_port("mem_size", roles.mem_size, HwDirection::Out, 2)?;
    let mem_wdata = check_port("mem_wdata", roles.mem_wdata, HwDirection::Out, 64)?;
    let retire = check_port("retire", roles.retire, HwDirection::Out, 1)?;
    let pc = check_port("pc", roles.pc, HwDirection::Out, 64)?;
    let insn = check_port("insn", roles.insn, HwDirection::Out, 32)?;
    let rd = check_port("rd", roles.rd, HwDirection::Out, 5)?;
    let data = check_port("data", roles.data, HwDirection::Out, 64)?;
    let mode = check_port("mode", roles.mode, HwDirection::Out, 2)?;
    let trap = check_port("trap", roles.trap, HwDirection::Out, 1)?;

    Ok(ValidatedBinding {
        clk,
        rst,
        boot,
        ticks,
        irq,
        mem_ready,
        mem_retry,
        mem_rdata,
        mem_error,
        mem_valid,
        mem_store,
        mem_addr,
        mem_size,
        mem_wdata,
        retire,
        pc,
        insn,
        rd,
        data,
        mode,
        trap,
        dram_base: roles.dram_base,
        dram_len: roles.dram_len,
        reset_cycles: roles.reset_cycles,
        ticks_div: roles.ticks_div,
        timer_irq_mask: roles.timer_irq_mask,
    })
}

struct GateInfo {
    predicate: usize,
    result: usize,
    when_true: bool,
    bit: bool,
}

#[derive(Default)]
struct BatchScope {
    parent: usize,
    depth: usize,
    active: bool,
    gate: Option<GateInfo>,
    definitions: Vec<usize>,
    pre_memo_loads: Vec<(usize, String)>,
    loads_at: Vec<Vec<(usize, String)>>,
    exit_loads: Vec<(usize, String)>,
}

fn common_scope(scopes: &[BatchScope], mut a: usize, mut b: usize) -> usize {
    while a != b {
        if scopes[a].depth >= scopes[b].depth {
            a = scopes[a].parent;
        } else {
            b = scopes[b].parent;
        }
    }
    a
}

#[allow(dead_code)]
#[derive(Clone, Copy, PartialEq, Eq)]
enum MemoMode {
    Direct,
    StagedInline,
    StagedOutline,
}

#[cfg(feature = "aot-prefix")]
struct MemoPlan {
    memo_idx: usize,
    home: usize,
    offset: usize,
    total_words: usize,
    mode: MemoMode,
    keys: Vec<usize>,
    outputs: Vec<usize>,
    driven_keys: BTreeSet<usize>,
}

#[allow(clippy::too_many_arguments)]
pub(super) fn plan_and_emit(
    c: &mut String,
    b: &ValidatedBinding,
    n_slots: usize,
    full_ops: &[Op],
    full_inputs: &[u64],
    full_outputs: &[u64],
    edge_ops: &[Op],
    edge_inputs: &[u64],
    state: &[u64],
    slot_masks: &[u64],
    #[cfg(any(feature = "aot-cone", feature = "aot-prefix"))] full_plan: Option<&cone::Plan>,
) -> Result<(), RuntimeError> {
    if full_inputs.get(b.clk).copied().unwrap_or(0) != 0 {
        return Err(reject("live low phase reads clock in combinational logic"));
    }
    if edge_inputs.get(b.clk).copied().unwrap_or(0) != 0 {
        return Err(reject("edge phase reads clock directly"));
    }
    if full_ops.iter().any(|op| op.dst().is_none()) {
        return Err(reject("low phase contains side-effecting op"));
    }
    if edge_ops.iter().any(|op| matches!(op, Op::Gather { .. })) {
        return Err(reject("edge phase contains Gather"));
    }

    let n = full_ops.len();
    let first = n_slots + 1;

    let mut init_ids = vec![0usize; n_slots];
    let mut known_mask = vec![0u64; first + n];
    for (slot, &live) in full_inputs.iter().enumerate() {
        if live != 0 {
            init_ids[slot] = slot + 1;
            known_mask[slot + 1] = slot_masks.get(slot).copied().unwrap_or(u64::MAX);
        }
    }

    let mut ver = init_ids.clone();
    let mut args = Vec::with_capacity(n);
    let mut expressions = Vec::with_capacity(n);
    let mut low_written = vec![false; n_slots];
    let mut low_ram_ranges = Vec::new();
    for (i, &op) in full_ops.iter().enumerate() {
        if let Op::Gather { base, depth, .. } = op
            && depth > 0
        {
            low_ram_ranges.push((base, base + depth));
        }
        let op_args = op.operands().map(|s| s.map_or(0, |slot| ver[slot]));
        args.push(op_args);
        let (rhs, out_mask) = emit::format_comb_rhs(op, &ver, &known_mask)
            .ok_or_else(|| reject("unsupported op in low phase"))?;
        expressions.push(rhs);
        let dst = op.dst().unwrap();
        let id = first + i;
        known_mask[id] = out_mask;
        ver[dst] = id;
        low_written[dst] = true;
    }
    let final_ver = ver;

    let mut edge_ram_ranges = Vec::new();
    for &op in edge_ops {
        if let Op::Scatter { base, depth, .. } = op
            && depth > 0
        {
            edge_ram_ranges.push((base, base + depth));
        }
    }
    let in_any_ram = |slot: usize| {
        low_ram_ranges
            .iter()
            .chain(&edge_ram_ranges)
            .any(|&(lo, hi)| slot >= lo && slot < hi)
    };

    let all_top_inputs = b.all_input_slots();
    for &in_slot in &all_top_inputs {
        if low_written[in_slot] || state[in_slot] != 0 || in_any_ram(in_slot) {
            return Err(reject(format!("top input slot {in_slot} aliases written storage")));
        }
    }
    for &out_slot in b.request_slots().iter().chain(&b.observe_slots()) {
        if in_any_ram(out_slot) {
            return Err(reject(format!("bound output slot {out_slot} overlaps RAM")));
        }
    }

    let mut low_published = vec![false; n_slots];
    for slot in 0..n_slots {
        if full_outputs[slot] != 0 && final_ver[slot] >= first {
            if full_inputs[slot] != 0 {
                return Err(reject(format!(
                    "low-phase published slot {slot} is also a raw live-in"
                )));
            }
            if state[slot] != 0 {
                return Err(reject(format!(
                    "low-phase published slot {slot} overlaps edge state"
                )));
            }
            if in_any_ram(slot) {
                return Err(reject(format!(
                    "low-phase published slot {slot} overlaps RAM"
                )));
            }
            low_published[slot] = true;
        }
    }

    // Every edge live-in written by low phase must be fully published by low phase.
    for (slot, &needed) in edge_inputs.iter().enumerate() {
        if needed == 0 {
            continue;
        }
        if low_written[slot] {
            if !low_published[slot] || (needed & !full_outputs[slot]) != 0 {
                return Err(reject(format!(
                    "edge input slot {slot} lacks full low-phase publication"
                )));
            }
        }
    }

    // Build normalized scope tree from cone::Plan (if present) or flat root scope.
    let mut scopes: Vec<BatchScope>;
    let arms: Vec<[usize; 2]>;
    #[allow(unused_mut)]
    let mut in_memo_of: Vec<Option<usize>> = vec![None; n];

    #[cfg(any(feature = "aot-cone", feature = "aot-prefix"))]
    if let Some(plan) = full_plan {
        scopes = plan
            .scopes
            .iter()
            .enumerate()
            .map(|(sid, sc)| BatchScope {
                parent: sc.parent,
                depth: sc.depth,
                active: sid == 0 || sc.work >= cone::MIN_WORK,
                gate: sc.gate.as_ref().map(|g| GateInfo {
                    predicate: g.predicate,
                    result: g.result,
                    when_true: g.when_true,
                    bit: g.bit,
                }),
                definitions: sc.definitions.clone(),
                ..Default::default()
            })
            .collect();
        arms = plan.arms.clone();
    } else {
        scopes = vec![BatchScope {
            active: true,
            definitions: (0..n).collect(),
            ..Default::default()
        }];
        arms = vec![[0; 2]; n];
    }

    #[cfg(not(any(feature = "aot-cone", feature = "aot-prefix")))]
    {
        scopes = vec![BatchScope {
            active: true,
            definitions: (0..n).collect(),
            ..Default::default()
        }];
        arms = vec![[0; 2]; n];
    }

    // Map each op to its enclosing scope.
    let mut final_scope = vec![0usize; n];
    for (sid, sc) in scopes.iter().enumerate() {
        for &op_idx in &sc.definitions {
            final_scope[op_idx] = sid;
        }
    }

    // Forward ResponseDescendants closure over all data, guard, Gather addr, merge dst edges.
    let mut resp_dep = vec![false; first + n];
    if full_inputs[b.mem_rdata] != 0 {
        resp_dep[b.mem_rdata + 1] = true;
    }
    if full_inputs[b.mem_error] != 0 {
        resp_dep[b.mem_error + 1] = true;
    }
    for i in 0..n {
        let mut dep = args[i].iter().any(|&a| a != 0 && resp_dep[a]);
        if !dep {
            let mut sc = final_scope[i];
            while sc != 0 {
                if let Some(g) = &scopes[sc].gate
                    && g.predicate != 0
                    && resp_dep[g.predicate]
                {
                    dep = true;
                    break;
                }
                sc = scopes[sc].parent;
            }
        }
        resp_dep[first + i] = dep;
    }

    // Backward ReqAncestors closure from all 5 request outputs.
    let mut req_anc = vec![false; first + n];
    for &s in &b.request_slots() {
        let vid = final_ver[s];
        if vid != 0 {
            req_anc[vid] = true;
        }
    }
    for i in (0..n).rev() {
        if !req_anc[first + i] {
            continue;
        }
        for &a in &args[i] {
            if a != 0 {
                req_anc[a] = true;
            }
        }
        let mut sc = final_scope[i];
        while sc != 0 {
            if let Some(g) = &scopes[sc].gate
                && g.predicate != 0
            {
                req_anc[g.predicate] = true;
            }
            sc = scopes[sc].parent;
        }
    }

    // Prove ReqAncestors ∩ ResponseDescendants == ∅.
    for id in 1..(first + n) {
        if req_anc[id] && resp_dep[id] {
            return Err(reject("response feeds request (ReqAncestors ∩ ResponseDescendants != ∅)"));
        }
    }

    // Classify multi-region memos (direct pure-state vs staged pending_k).
    // Only keep a memo when it has no response-dependent key and every key is
    // already available at the top of `memo.home` where `emit_memo_check` runs.
    // Any other memo (including every response-keyed memo) is dissolved back
    // into inline FastOp emission so pre-probe / pre-check reads cannot see
    // stale memo slots from the previous cycle.
    let driven_slots = b.driven_input_slots();
    #[cfg(feature = "aot-prefix")]
    let mut memo_plans: Vec<MemoPlan> = Vec::new();
    #[cfg(feature = "aot-prefix")]
    if let Some(plan) = full_plan {
        for (orig_m_idx, memo) in plan.memos.iter().enumerate() {
            let uses_resp = memo.keys.iter().any(|&k| resp_dep[k]);
            if uses_resp {
                continue;
            }
            let all_keys_available_at_home_top = memo.keys.iter().all(|&k| {
                if k < first {
                    return true;
                }
                let def_op = k - first;
                if let Some(prev_plan_idx) = in_memo_of[def_op] {
                    let prev = &memo_plans[prev_plan_idx];
                    prev.outputs.contains(&k)
                        && prev.home != memo.home
                        && common_scope(&scopes, memo.home, prev.home) == prev.home
                } else {
                    let sc = final_scope[def_op];
                    sc != memo.home && common_scope(&scopes, memo.home, sc) == sc
                }
            });
            if !all_keys_available_at_home_top {
                continue;
            }
            let all_keys_pure_state = memo.keys.iter().all(|&k| {
                k != 0
                    && k < first
                    && !all_top_inputs.contains(&(k - 1))
                    && !low_written[k - 1]
                    && !in_any_ram(k - 1)
            });
            let mut driven_keys = BTreeSet::new();
            for &k in &memo.keys {
                if k != 0 && k < first && driven_slots.contains(&(k - 1)) {
                    driven_keys.insert(k);
                }
            }
            let mode = if memo.should_outline(first) && all_keys_pure_state {
                MemoMode::Direct
            } else if memo.should_outline(first) {
                MemoMode::StagedOutline
            } else {
                MemoMode::StagedInline
            };
            let plan_idx = memo_plans.len();
            for (i, &member) in memo.body.iter().enumerate() {
                if member {
                    in_memo_of[i] = Some(plan_idx);
                }
            }
            memo_plans.push(MemoPlan {
                memo_idx: orig_m_idx,
                home: memo.home,
                offset: memo.offset,
                total_words: memo.total_words(),
                mode,
                keys: memo.keys.iter().copied().collect(),
                outputs: memo.outputs.iter().copied().collect(),
                driven_keys,
            });
        }
    }

    // Helper: check whether a scope subtree contains any response-dependent op.
    let mut scope_has_resp = vec![false; scopes.len()];
    for i in 0..n {
        if in_memo_of[i].is_some() {
            continue;
        }
        if resp_dep[first + i] {
            let mut sc = final_scope[i];
            while sc != 0 {
                scope_has_resp[sc] = true;
                sc = scopes[sc].parent;
            }
        }
    }

    let is_root_op_resp = |scopes: &[BatchScope], op_idx: usize| -> bool {
        if in_memo_of[op_idx].is_some() {
            return false;
        }
        if resp_dep[first + op_idx] {
            return true;
        }
        arms[op_idx]
            .iter()
            .any(|&child| child != 0 && scopes[child].active && scope_has_resp[child])
    };

    // Helper to compute pos_in_scope & launched_by_pos for current scopes[0].definitions.
    let build_positions = |scopes: &[BatchScope], arms: &[[usize; 2]]| -> (Vec<usize>, Vec<usize>) {
        let mut pos_in_scope = vec![0usize; n];
        let mut launched_by_pos = vec![0usize; scopes.len()];
        for sc in scopes {
            for (pos, &op_idx) in sc.definitions.iter().enumerate() {
                pos_in_scope[op_idx] = pos;
                for &child in &arms[op_idx] {
                    if child != 0 && scopes[child].active {
                        launched_by_pos[child] = pos;
                    }
                }
            }
        }
        (pos_in_scope, launched_by_pos)
    };

    let (mut pos_in_scope, mut launched_by_pos) = build_positions(&scopes, &arms);

    // Determine root position for a final_ver SSA ID.
    let root_def_pos = |vid: usize,
                        scopes: &[BatchScope],
                        pos_in_scope: &[usize],
                        launched_by_pos: &[usize]|
     -> Result<Option<usize>, RuntimeError> {
        if vid < first {
            return Ok(None);
        }
        let op_idx = vid - first;
        if let Some(_m_idx) = in_memo_of[op_idx] {
            #[cfg(feature = "aot-prefix")]
            {
                let mp = &memo_plans[_m_idx];
                if mp.home == 0 && mp.outputs.contains(&vid) {
                    return Ok(None);
                }
            }
            return Err(reject("value lives inside non-root memo"));
        }
        let sc = final_scope[op_idx];
        if sc == 0 {
            return Ok(Some(pos_in_scope[op_idx]));
        }
        if scopes[sc].active
            && scopes[sc].parent == 0
            && scopes[sc].gate.as_ref().is_some_and(|g| g.result == vid)
        {
            return Ok(Some(launched_by_pos[sc]));
        }
        Err(reject("value is not defined in root scope"))
    };

    let compute_bounds = |scopes: &[BatchScope],
                          pos_in_scope: &[usize],
                          launched_by_pos: &[usize]|
     -> Result<(Option<usize>, Option<usize>), RuntimeError> {
        let mut lo: Option<usize> = None;
        for &s in &b.request_slots() {
            if let Some(pos) = root_def_pos(final_ver[s], scopes, pos_in_scope, launched_by_pos)? {
                lo = Some(lo.map_or(pos, |old| old.max(pos)));
            }
        }
        let mut hi: Option<usize> = None;
        for (pos, &op_idx) in scopes[0].definitions.iter().enumerate() {
            if is_root_op_resp(scopes, op_idx) {
                hi = Some(pos);
                break;
            }
        }
        Ok((lo, hi))
    };

    let (mut lo, mut hi) = compute_bounds(&scopes, &pos_in_scope, &launched_by_pos)?;

    // If a response-dependent root unit appears before the last request unit in
    // the original topological order, stable-partition root definitions into
    // [non-response units, response units]. Because resp_dep is forward-closed,
    // no non-response unit can depend on a response unit.
    if let (Some(l), Some(h)) = (lo, hi)
        && l >= h
    {
        let mut pre = Vec::with_capacity(scopes[0].definitions.len());
        let mut post = Vec::with_capacity(scopes[0].definitions.len());
        for &op_idx in &scopes[0].definitions {
            if is_root_op_resp(&scopes, op_idx) {
                post.push(op_idx);
            } else {
                pre.push(op_idx);
            }
        }
        pre.extend(post);
        scopes[0].definitions = pre;
        let rebuilt = build_positions(&scopes, &arms);
        pos_in_scope = rebuilt.0;
        launched_by_pos = rebuilt.1;
        let bounds = compute_bounds(&scopes, &pos_in_scope, &launched_by_pos)?;
        lo = bounds.0;
        hi = bounds.1;
    }

    let probe_insert_at = lo.map_or(0, |l| l + 1);
    if let Some(h) = hi
        && probe_insert_at > h
    {
        return Err(reject("cannot order DRAM probe strictly before response consumers"));
    }

    // Verify all 7 observation outputs and all forwarded edge inputs are available in root scope 0.
    for &s in &b.observe_slots() {
        let _ = root_def_pos(final_ver[s], &scopes, &pos_in_scope, &launched_by_pos)?;
    }
    for (slot, &needed) in edge_inputs.iter().enumerate() {
        if needed != 0 && low_published[slot] {
            let _ = root_def_pos(final_ver[slot], &scopes, &pos_in_scope, &launched_by_pos)?;
        }
    }

    // Verify topological order of root units (catching any invalid dependency across partition).
    let mut root_ord = vec![None::<usize>; first + n];
    for (pos, &op_idx) in scopes[0].definitions.iter().enumerate() {
        if in_memo_of[op_idx].is_some() {
            continue;
        }
        root_ord[first + op_idx] = Some(pos);
        let mut stack = Vec::new();
        for &child in &arms[op_idx] {
            if child != 0 && scopes[child].active {
                stack.push(child);
            }
        }
        while let Some(sc) = stack.pop() {
            for &sub_op in &scopes[sc].definitions {
                if in_memo_of[sub_op].is_none() {
                    root_ord[first + sub_op] = Some(pos);
                }
                for &child in &arms[sub_op] {
                    if child != 0 && scopes[child].active {
                        stack.push(child);
                    }
                }
            }
        }
    }
    for (pos, &op_idx) in scopes[0].definitions.iter().enumerate() {
        if in_memo_of[op_idx].is_some() {
            continue;
        }
        let mut check_ops = vec![op_idx];
        let mut stack = Vec::new();
        for &child in &arms[op_idx] {
            if child != 0 && scopes[child].active {
                stack.push(child);
            }
        }
        while let Some(sc) = stack.pop() {
            if let Some(g) = &scopes[sc].gate
                && g.predicate >= first
                && in_memo_of[g.predicate - first].is_none()
                && let Some(dep_pos) = root_ord[g.predicate]
                && dep_pos > pos
            {
                return Err(reject("root schedule violates guard topological order"));
            }
            for &sub_op in &scopes[sc].definitions {
                if in_memo_of[sub_op].is_none() {
                    check_ops.push(sub_op);
                }
                for &child in &arms[sub_op] {
                    if child != 0 && scopes[child].active {
                        stack.push(child);
                    }
                }
            }
        }
        for cur in check_ops {
            for &dep in &args[cur] {
                if dep >= first
                    && in_memo_of[dep - first].is_none()
                    && let Some(dep_pos) = root_ord[dep]
                    && dep_pos > pos
                {
                    return Err(reject("root schedule violates topological order"));
                }
            }
        }
    }

    // Schedule late loads (raw non-driven live-ins and memo outputs) into scopes.
    for sc in &mut scopes {
        sc.pre_memo_loads.clear();
        sc.loads_at = vec![Vec::new(); sc.definitions.len()];
        sc.exit_loads.clear();
    }
    let mut pre_probe_loads: Vec<(usize, String)> = Vec::new();

    // 1) Raw non-driven live-ins (1..first excluding driven_slots).
    let mut input_home = vec![None::<usize>; first];
    let mut input_min_pos = vec![usize::MAX; first];
    #[allow(unused_mut)]
    let mut input_pre_memo = vec![false; first];
    let mut input_at_probe = vec![false; first];
    let mut input_at_exit = vec![false; first];

    let record_raw_use = |id: usize,
                          use_scope: usize,
                          use_pos: usize,
                          scopes: &[BatchScope],
                          launched_by_pos: &[usize],
                          input_home: &mut [Option<usize>]| {
        if id == 0 || id >= first || driven_slots.contains(&(id - 1)) {
            return;
        }
        let home = &mut input_home[id];
        *home = Some(home.map_or(use_scope, |old| common_scope(scopes, old, use_scope)));
        let _ = (use_pos, launched_by_pos);
    };

    for (i, deps) in args.iter().enumerate() {
        if in_memo_of[i].is_some() {
            continue;
        }
        for &id in deps {
            record_raw_use(
                id,
                final_scope[i],
                pos_in_scope[i],
                &scopes,
                &launched_by_pos,
                &mut input_home,
            );
        }
    }
    #[cfg(feature = "aot-prefix")]
    for mp in &memo_plans {
        for &id in &mp.keys {
            if id != 0 && id < first && !driven_slots.contains(&(id - 1)) {
                let home = &mut input_home[id];
                *home = Some(home.map_or(mp.home, |old| common_scope(&scopes, old, mp.home)));
            }
        }
    }
    for &s in &b.request_slots() {
        let id = final_ver[s];
        if id != 0 && id < first && !driven_slots.contains(&(id - 1)) {
            input_home[id] = Some(0);
            input_at_probe[id] = true;
        }
    }
    for &s in &b.observe_slots() {
        let id = final_ver[s];
        if id != 0 && id < first && !driven_slots.contains(&(id - 1)) {
            input_home[id] = Some(0);
            input_at_exit[id] = true;
        }
    }

    for (i, deps) in args.iter().enumerate() {
        if in_memo_of[i].is_some() {
            continue;
        }
        for &id in deps {
            if id != 0
                && id < first
                && !driven_slots.contains(&(id - 1))
                && let Some(home) = input_home[id]
            {
                let mut cur_scope = final_scope[i];
                let mut cur_pos = pos_in_scope[i];
                while cur_scope != home {
                    cur_pos = launched_by_pos[cur_scope];
                    cur_scope = scopes[cur_scope].parent;
                }
                input_min_pos[id] = input_min_pos[id].min(cur_pos);
            }
        }
    }
    #[cfg(feature = "aot-prefix")]
    for mp in &memo_plans {
        for &id in &mp.keys {
            if id != 0
                && id < first
                && !driven_slots.contains(&(id - 1))
                && let Some(home) = input_home[id]
            {
                if mp.home == home {
                    input_pre_memo[id] = true;
                } else {
                    let mut cur_scope = mp.home;
                    let mut cur_pos = 0;
                    while cur_scope != home {
                        cur_pos = launched_by_pos[cur_scope];
                        cur_scope = scopes[cur_scope].parent;
                    }
                    input_min_pos[id] = input_min_pos[id].min(cur_pos);
                }
            }
        }
    }

    for id in 1..first {
        let Some(home) = input_home[id] else {
            continue;
        };
        let load_expr = format!("p[{}]", id - 1);
        if input_pre_memo[id] {
            scopes[home].pre_memo_loads.push((id, load_expr));
        } else if home == 0 && input_at_probe[id] && input_min_pos[id] >= probe_insert_at {
            pre_probe_loads.push((id, load_expr));
        } else if input_min_pos[id] < scopes[home].loads_at.len() {
            scopes[home].loads_at[input_min_pos[id]].push((id, load_expr));
        } else if home == 0 && input_at_exit[id] {
            scopes[0].exit_loads.push((id, load_expr));
        }
    }

    // 2) Memo output loads (direct `p[offset+...]` or staged `view_k[...]`).
    #[cfg(feature = "aot-prefix")]
    if !memo_plans.is_empty() {
        let mut op_consumers: Vec<Vec<usize>> = vec![Vec::new(); n];
        for (i, deps) in args.iter().enumerate() {
            if in_memo_of[i].is_some() {
                continue;
            }
            for &id in deps {
                if id >= first && in_memo_of[id - first].is_some() {
                    op_consumers[id - first].push(i);
                }
            }
        }
        let mut req_ids = BTreeSet::new();
        for &s in &b.request_slots() {
            if final_ver[s] >= first {
                req_ids.insert(final_ver[s]);
            }
        }
        let mut exit_needed_ids = BTreeSet::new();
        for &s in &b.observe_slots() {
            if final_ver[s] >= first {
                exit_needed_ids.insert(final_ver[s]);
            }
        }
        for (slot, &needed) in edge_inputs.iter().enumerate() {
            if needed != 0 && low_published[slot] && final_ver[slot] >= first {
                exit_needed_ids.insert(final_ver[slot]);
            }
        }

        for plan_idx in 0..memo_plans.len() {
            let mp = &memo_plans[plan_idx];
            let orig_idx = mp.memo_idx;
            let key_len = mp.keys.len();
            let offset = mp.offset;
            let mode = mp.mode;
            let outs = mp.outputs.clone();
            for (out_pos, out_id) in outs.into_iter().enumerate() {
                let rel = 1 + key_len + out_pos;
                let load_expr = match mode {
                    MemoMode::Direct => format!("p[{}]", offset + rel),
                    MemoMode::StagedInline | MemoMode::StagedOutline => {
                        format!("view_{orig_idx}[{rel}]")
                    }
                };
                let mut out_home: Option<usize> = None;
                for &consumer in &op_consumers[out_id - first] {
                    let s = final_scope[consumer];
                    out_home = Some(out_home.map_or(s, |old| common_scope(&scopes, old, s)));
                }
                for (k, m2) in memo_plans.iter().enumerate() {
                    if k != plan_idx && m2.keys.contains(&out_id) {
                        out_home = Some(
                            out_home.map_or(m2.home, |old| common_scope(&scopes, old, m2.home)),
                        );
                    }
                }
                let at_probe = req_ids.contains(&out_id);
                let at_exit = exit_needed_ids.contains(&out_id);
                if at_probe || at_exit {
                    out_home = Some(0);
                }
                let Some(out_home) = out_home else {
                    continue;
                };
                let mut needs_pre_memo = false;
                let mut out_min_pos = usize::MAX;
                for &consumer in &op_consumers[out_id - first] {
                    let mut cur_scope = final_scope[consumer];
                    let mut cur_pos = pos_in_scope[consumer];
                    while cur_scope != out_home {
                        cur_pos = launched_by_pos[cur_scope];
                        cur_scope = scopes[cur_scope].parent;
                    }
                    out_min_pos = out_min_pos.min(cur_pos);
                }
                for (k, m2) in memo_plans.iter().enumerate() {
                    if k != plan_idx && m2.keys.contains(&out_id) {
                        if m2.home == out_home {
                            needs_pre_memo = true;
                        } else {
                            let mut cur_scope = m2.home;
                            let mut cur_pos = 0;
                            while cur_scope != out_home {
                                cur_pos = launched_by_pos[cur_scope];
                                cur_scope = scopes[cur_scope].parent;
                            }
                            out_min_pos = out_min_pos.min(cur_pos);
                        }
                    }
                }
                if needs_pre_memo {
                    scopes[out_home].pre_memo_loads.push((out_id, load_expr));
                } else if out_home == 0 && at_probe && out_min_pos >= probe_insert_at {
                    pre_probe_loads.push((out_id, load_expr));
                } else if out_min_pos < scopes[out_home].loads_at.len() {
                    scopes[out_home].loads_at[out_min_pos].push((out_id, load_expr));
                } else {
                    scopes[out_home].exit_loads.push((out_id, load_expr));
                }
            }
        }
    }

    // Resolve expressions for request, observe, and edge-forwarded slots.
    let resolve_expr = |slot: usize| -> String {
        let vid = final_ver[slot];
        if vid == 0 {
            "0ULL".to_owned()
        } else if vid < first {
            let s = vid - 1;
            if s == b.rst {
                "0ULL".to_owned()
            } else if s == b.ticks {
                "ticks".to_owned()
            } else if s == b.irq {
                "irq".to_owned()
            } else if s == b.mem_rdata {
                "response".to_owned()
            } else if s == b.mem_error {
                "error".to_owned()
            } else {
                format!("v{vid}")
            }
        } else {
            format!("v{vid}")
        }
    };

    let req_valid = resolve_expr(b.mem_valid);
    let req_store = resolve_expr(b.mem_store);
    let req_addr = resolve_expr(b.mem_addr);
    let req_size = resolve_expr(b.mem_size);
    let req_wdata = resolve_expr(b.mem_wdata);

    let obs_retire = resolve_expr(b.retire);
    let obs_pc = resolve_expr(b.pc);
    let obs_insn = resolve_expr(b.insn);
    let obs_rd = resolve_expr(b.rd);
    let obs_data = resolve_expr(b.data);
    let obs_mode = resolve_expr(b.mode);
    let obs_trap = resolve_expr(b.trap);

    let mut forwarded: Vec<Option<String>> = vec![None; n_slots];
    for (slot, &needed) in edge_inputs.iter().enumerate() {
        if needed == 0 {
            continue;
        }
        if low_published[slot] {
            forwarded[slot] = Some(format!("v{}", final_ver[slot]));
        } else if slot == b.rst {
            forwarded[slot] = Some("0ULL".to_owned());
        } else if slot == b.ticks {
            forwarded[slot] = Some("ticks".to_owned());
        } else if slot == b.irq {
            forwarded[slot] = Some("irq".to_owned());
        } else if slot == b.mem_rdata {
            forwarded[slot] = Some("response".to_owned());
        } else if slot == b.mem_error {
            forwarded[slot] = Some("error".to_owned());
        }
    }

    // Build edge body into a buffer first so we can reject cleanly before mutating `c`.
    let mut edge_buf = String::new();
    if !edge_opt::emit_batch_edge(
        &mut edge_buf,
        edge_ops,
        edge_inputs,
        state,
        slot_masks,
        b.rst,
        &forwarded,
    ) {
        return Err(reject("edge phase cannot be specialized for batch fusion"));
    }

    // Emit C code into a temporary buffer, then append atomically to `c`.
    let mut out = String::new();
    writeln!(
        out,
        "/* aot-batch v{ABI_VERSION} base={:#x} len={} rst_cyc={} div={} irq={:#x} probe={} */",
        b.dram_base, b.dram_len, b.reset_cycles, b.ticks_div, b.timer_irq_mask, probe_insert_at
    )
    .unwrap();

    // Emit any staged cold memo helpers (reusing prefix.rs's miss body).
    #[cfg(feature = "aot-prefix")]
    let mut any_staged_memo = false;
    #[cfg(not(feature = "aot-prefix"))]
    let any_staged_memo = false;
    #[cfg(feature = "aot-prefix")]
    if let Some(plan) = full_plan {
        for mp in &memo_plans {
            if mp.mode != MemoMode::Direct {
                any_staged_memo = true;
            }
            if mp.mode == MemoMode::StagedOutline {
                plan.memos[mp.memo_idx].write_staged_cold_helper(
                    &mut out,
                    mp.memo_idx,
                    plan,
                    &mp.driven_keys,
                );
            }
        }
    }

    out.push_str(
        r#"#if __BYTE_ORDER__ != __ORDER_LITTLE_ENDIAN__
#error little-endian only
#endif
typedef uint32_t (*SylEventFn)(void*, const U*, uint32_t, uint32_t);
static inline U syl_fold(U h, const U *w, unsigned n) {
    for (unsigned i=0;i<n;i++) h=((h<<7)|(h>>57)) ^ w[i];
    return h*0x9e3779b97f4a7c15ULL;
}
static __attribute__((section(".text.hot"))) inline U syl_ram_get(const uint8_t *ram, U off, U len, U n) {
    U v=0;
    if (__builtin_expect(off <= len - 8, 1)) {
        __builtin_memcpy(&v, ram + off, 8);
        return n == 8 ? v : (v & ((1ULL << (n << 3)) - 1));
    }
    const uint8_t *a = ram + off;
    switch(n){
        case 1: return *a;
        case 2: __builtin_memcpy(&v,a,2); break;
        case 4: __builtin_memcpy(&v,a,4); break;
        case 8: __builtin_memcpy(&v,a,8); break;
    }
    return v;
}
static inline void syl_ram_put(uint8_t *a, U n, U d) {
    switch(n){
        case 1: *a=(uint8_t)d; break;
        case 2: __builtin_memcpy(a,&d,2); break;
        case 4: __builtin_memcpy(a,&d,4); break;
        case 8: __builtin_memcpy(a,&d,8); break;
    }
}
"#,
    );
    if any_staged_memo {
        out.push_str(
            r#"static inline void syl_copy_words(U * __restrict dst, const U * __restrict src, unsigned n) {
    for (unsigned i=0;i<n;++i) {
        dst[i]=src[i];
        __asm__ volatile("" : : "r"(dst), "r"(src) : "memory");
    }
}
"#,
        );
    }

    out.push_str(
        r#"#define SYL_EVT(N,SAVE,...) do { const U packet[N]={__VA_ARGS__}; \
 h=syl_fold(h,packet,N); if (TRACE && sink(ctx,packet,N,(SAVE))) {rc=5;goto finish;} } while(0)
static inline __attribute__((always_inline)) uint32_t syl_run_core(
 U * __restrict p, uint8_t * __restrict ram, U len, U * __restrict io,
 U budget, SylEventFn sink, void *ctx, const int TRACE) {
"#,
    );
    writeln!(
        out,
        "    if (io[0]!={ABI_VERSION} || io[1]!={IO_BYTES} || len!={}ULL || !budget ||",
        b.dram_len
    )
    .unwrap();
    writeln!(
        out,
        "        budget>65536-(io[2]&65535) || budget>UINT64_MAX-io[2] || io[10]>15 ||"
    )
    .unwrap();
    writeln!(
        out,
        "        p[{}]!=0 || p[{}]!={}ULL || p[{}]!=1 || p[{}]!=0) return 6;",
        b.clk, b.boot, b.dram_base, b.mem_ready, b.mem_retry
    )
    .unwrap();
    writeln!(out, "    const U start=io[2], cmp=io[4];").unwrap();
    writeln!(
        out,
        "    U done=0, h=io[5], bus=io[6], writes=io[7], ret=io[8], first=io[10];"
    )
    .unwrap();
    writeln!(
        out,
        "    U tick_q=start/{}ULL;",
        b.ticks_div
    )
    .unwrap();
    if b.ticks_div > 1 {
        if b.ticks_div <= u32::MAX as u64 {
            writeln!(
                out,
                "    unsigned tick_r=(unsigned)(start%{}ULL);",
                b.ticks_div
            )
            .unwrap();
        } else {
            writeln!(out, "    U tick_r=start%{}ULL;", b.ticks_div).unwrap();
        }
    }
    writeln!(
        out,
        "    U cur_ticks=p[{}], cur_irq=p[{}], cur_rdata=p[{}], cur_err=p[{}];",
        b.ticks, b.irq, b.mem_rdata, b.mem_error
    )
    .unwrap();
    writeln!(out, "    uint32_t rc=0;").unwrap();
    writeln!(out, "    while (done < budget) {{").unwrap();
    writeln!(out, "        const U c=start+done;").unwrap();
    if b.reset_cycles > 0 {
        writeln!(
            out,
            "        if (__builtin_expect(c < {}ULL, 0)) {{ rc=1; break; }}",
            b.reset_cycles
        )
        .unwrap();
    }
    writeln!(out, "        const U ticks=tick_q;").unwrap();
    writeln!(
        out,
        "        const U irq=__builtin_expect(ticks >= cmp, 0) ? {}ULL : 0;",
        b.timer_irq_mask
    )
    .unwrap();
    if b.reset_cycles > 0 {
        writeln!(
            out,
            "        const U timer=__builtin_expect(ticks != cur_ticks || irq != cur_irq, 0);"
        )
        .unwrap();
    } else {
        writeln!(
            out,
            "        const U timer=__builtin_expect(c == 0 || ticks != cur_ticks || irq != cur_irq, 0);"
        )
        .unwrap();
    }

    // Declare staged memo scratch buffers.
    #[cfg(feature = "aot-prefix")]
    for mp in &memo_plans {
        if mp.mode != MemoMode::Direct {
            writeln!(
                out,
                "        U pending_{}[{}]; const U *view_{}=p+{};",
                mp.memo_idx, mp.total_words, mp.memo_idx, mp.offset
            )
            .unwrap();
        }
    }

    writeln!(out, "        const U v0=0;").unwrap();
    if full_inputs[b.rst] != 0 {
        writeln!(out, "        const U v{}=0;", b.rst + 1).unwrap();
    }
    if full_inputs[b.ticks] != 0 {
        writeln!(out, "        const U v{}=ticks;", b.ticks + 1).unwrap();
    }
    if full_inputs[b.irq] != 0 {
        writeln!(out, "        const U v{}=irq;", b.irq + 1).unwrap();
    }

    // Emission-time dominance tracking: every read of a kept memo output must
    // be dominated by that memo's key-check & miss-update emission.
    #[cfg(feature = "aot-prefix")]
    let mut out_owner: Vec<Option<usize>> = vec![None; first + n];
    #[cfg(feature = "aot-prefix")]
    for (plan_idx, mp) in memo_plans.iter().enumerate() {
        for &out_id in &mp.outputs {
            out_owner[out_id] = Some(plan_idx);
        }
    }
    #[cfg(feature = "aot-prefix")]
    let mut memo_checked: Vec<bool> = vec![false; memo_plans.len()];

    #[cfg(feature = "aot-prefix")]
    let check_id_dom = |id: usize, memo_checked: &[bool]| -> Result<(), RuntimeError> {
        if let Some(p_idx) = out_owner[id]
            && !memo_checked[p_idx]
        {
            return Err(reject("memo output read before memo check"));
        }
        Ok(())
    };

    // Helper to emit a memo hit/miss check block and verify key dominance.
    #[cfg(feature = "aot-prefix")]
    let emit_memo_check = |out: &mut String,
                           plan_idx: usize,
                           mp: &MemoPlan,
                           memo_checked: &mut [bool]|
     -> Result<(), RuntimeError> {
        for &kid in &mp.keys {
            check_id_dom(kid, memo_checked)?;
        }
        match mp.mode {
            MemoMode::Direct => {
                writeln!(out, "{{\nU *memo=p+{};", mp.offset).unwrap();
                out.push_str("if (__builtin_expect(!(memo[0]");
                for (k, &kid) in mp.keys.iter().enumerate() {
                    write!(out, " && memo[{}]==v{kid}", k + 1).unwrap();
                }
                out.push_str("), 0)) {\n");
                writeln!(out, "syl_full_memo_{}(p);", mp.memo_idx).unwrap();
                out.push_str("}\n}\n");
            }
            MemoMode::StagedOutline => {
                writeln!(out, "{{\nconst U *memo=p+{};", mp.offset).unwrap();
                out.push_str("if (__builtin_expect(!(memo[0]");
                for (k, &kid) in mp.keys.iter().enumerate() {
                    write!(out, " && memo[{}]==v{kid}", k + 1).unwrap();
                }
                out.push_str("), 0)) {\n");
                write!(out, "syl_batch_memo_{}(p, pending_{}", mp.memo_idx, mp.memo_idx).unwrap();
                for &kid in &mp.keys {
                    if mp.driven_keys.contains(&kid) {
                        write!(out, ", v{kid}").unwrap();
                    }
                }
                writeln!(out, ");\nview_{}=pending_{};\n}}\n}}", mp.memo_idx, mp.memo_idx).unwrap();
            }
            MemoMode::StagedInline => {
                writeln!(out, "{{\nconst U *memo=p+{};", mp.offset).unwrap();
                out.push_str("if (__builtin_expect(!(memo[0]");
                for (k, &kid) in mp.keys.iter().enumerate() {
                    write!(out, " && memo[{}]==v{kid}", k + 1).unwrap();
                }
                out.push_str("), 0)) {\n");
                let plan = full_plan.unwrap();
                let target = format!("pending_{}", mp.memo_idx);
                plan.memos[mp.memo_idx].write_miss_body_to(out, plan, &target);
                writeln!(out, "view_{}=pending_{};\n}}\n}}", mp.memo_idx, mp.memo_idx).unwrap();
            }
        }
        memo_checked[plan_idx] = true;
        Ok(())
    };

    // Recursive emitter for non-root cone guard scopes.
    #[allow(clippy::too_many_arguments)]
    fn emit_child_scope(
        out: &mut String,
        sid: usize,
        first: usize,
        scopes: &[BatchScope],
        arms: &[[usize; 2]],
        expressions: &[String],
        in_memo_of: &[Option<usize>],
        #[cfg(feature = "aot-prefix")] memo_plans: &[MemoPlan],
        #[cfg(feature = "aot-prefix")] out_owner: &[Option<usize>],
        #[cfg(feature = "aot-prefix")] memo_checked: &mut [bool],
        #[cfg(feature = "aot-prefix")] emit_memo_check: &dyn Fn(
            &mut String,
            usize,
            &MemoPlan,
            &mut [bool],
        ) -> Result<(), RuntimeError>,
    ) -> Result<(), RuntimeError> {
        #[cfg(feature = "aot-prefix")]
        let saved_checked = memo_checked.to_vec();
        let sc = &scopes[sid];
        if let Some(g) = &sc.gate {
            let test = if g.when_true { "!=" } else { "==" };
            let mask = if g.bit { " & 1ULL" } else { "" };
            writeln!(
                out,
                "U v{}=0; if ((v{}{mask}) {test} 0) {{",
                g.result, g.predicate
            )
            .unwrap();
        }
        for (load_id, expr) in &sc.pre_memo_loads {
            #[cfg(feature = "aot-prefix")]
            if let Some(p_idx) = out_owner[*load_id]
                && !memo_checked[p_idx]
            {
                return Err(reject("memo output read before memo check"));
            }
            writeln!(out, "const U v{load_id}={expr};").unwrap();
        }
        #[cfg(feature = "aot-prefix")]
        for (plan_idx, mp) in memo_plans.iter().enumerate() {
            if mp.home == sid {
                emit_memo_check(out, plan_idx, mp, memo_checked)?;
            }
        }
        for (pos, &op_idx) in sc.definitions.iter().enumerate() {
            if let Some(loads) = sc.loads_at.get(pos) {
                for (load_id, expr) in loads {
                    #[cfg(feature = "aot-prefix")]
                    if let Some(p_idx) = out_owner[*load_id]
                        && !memo_checked[p_idx]
                    {
                        return Err(reject("memo output read before memo check"));
                    }
                    writeln!(out, "const U v{load_id}={expr};").unwrap();
                }
            }
            if in_memo_of[op_idx].is_some() {
                continue;
            }
            for &child in &arms[op_idx] {
                if child != 0 && scopes[child].active {
                    emit_child_scope(
                        out,
                        child,
                        first,
                        scopes,
                        arms,
                        expressions,
                        in_memo_of,
                        #[cfg(feature = "aot-prefix")]
                        memo_plans,
                        #[cfg(feature = "aot-prefix")]
                        out_owner,
                        #[cfg(feature = "aot-prefix")]
                        memo_checked,
                        #[cfg(feature = "aot-prefix")]
                        emit_memo_check,
                    )?;
                }
            }
            let value = first + op_idx;
            let ty = if sc.gate.as_ref().is_some_and(|g| g.result == value) {
                ""
            } else {
                "const U "
            };
            writeln!(out, "{ty}v{value}={};", expressions[op_idx]).unwrap();
        }
        for (load_id, expr) in &sc.exit_loads {
            #[cfg(feature = "aot-prefix")]
            if let Some(p_idx) = out_owner[*load_id]
                && !memo_checked[p_idx]
            {
                return Err(reject("memo output read before memo check"));
            }
            writeln!(out, "const U v{load_id}={expr};").unwrap();
        }
        if sc.gate.is_some() {
            out.push_str("}\n");
        }
        #[cfg(feature = "aot-prefix")]
        memo_checked.copy_from_slice(&saved_checked);
        Ok(())
    }

    // Emit root scope 0 pre-memo loads and root memos.
    for (load_id, expr) in &scopes[0].pre_memo_loads {
        #[cfg(feature = "aot-prefix")]
        check_id_dom(*load_id, &memo_checked)?;
        writeln!(out, "const U v{load_id}={expr};").unwrap();
    }
    #[cfg(feature = "aot-prefix")]
    for (plan_idx, mp) in memo_plans.iter().enumerate() {
        if mp.home == 0 {
            emit_memo_check(&mut out, plan_idx, mp, &mut memo_checked)?;
        }
    }

    let emit_root_range = |out: &mut String,
                           range: std::ops::Range<usize>,
                           #[cfg(feature = "aot-prefix")] memo_checked: &mut [bool]|
     -> Result<(), RuntimeError> {
        for pos in range {
            let op_idx = scopes[0].definitions[pos];
            if let Some(loads) = scopes[0].loads_at.get(pos) {
                for (load_id, expr) in loads {
                    #[cfg(feature = "aot-prefix")]
                    check_id_dom(*load_id, memo_checked)?;
                    writeln!(out, "const U v{load_id}={expr};").unwrap();
                }
            }
            if in_memo_of[op_idx].is_some() {
                continue;
            }
            for &child in &arms[op_idx] {
                if child != 0 && scopes[child].active {
                    emit_child_scope(
                        out,
                        child,
                        first,
                        &scopes,
                        &arms,
                        &expressions,
                        &in_memo_of,
                        #[cfg(feature = "aot-prefix")]
                        &memo_plans,
                        #[cfg(feature = "aot-prefix")]
                        &out_owner,
                        #[cfg(feature = "aot-prefix")]
                        memo_checked,
                        #[cfg(feature = "aot-prefix")]
                        &emit_memo_check,
                    )?;
                }
            }
            let value = first + op_idx;
            writeln!(out, "const U v{value}={};", expressions[op_idx]).unwrap();
        }
        Ok(())
    };

    // Emit pre-probe root units `0..probe_insert_at`.
    emit_root_range(
        &mut out,
        0..probe_insert_at,
        #[cfg(feature = "aot-prefix")]
        &mut memo_checked,
    )?;
    for (load_id, expr) in &pre_probe_loads {
        #[cfg(feature = "aot-prefix")]
        check_id_dom(*load_id, &memo_checked)?;
        writeln!(out, "const U v{load_id}={expr};").unwrap();
    }
    #[cfg(feature = "aot-prefix")]
    for &s in &b.request_slots() {
        check_id_dom(final_ver[s], &memo_checked)?;
    }

    // Inline DRAM probe right after root unit `lo`.
    writeln!(
        out,
        "        const U valid=({req_valid}) & 1ULL;"
    )
    .unwrap();
    writeln!(
        out,
        "        const U store=valid ? (({req_store}) & 1ULL) : 0;"
    )
    .unwrap();
    writeln!(out, "        const U addr=valid ? ({req_addr}) : 0;").unwrap();
    writeln!(
        out,
        "        const U n=valid ? (1ULL << (({req_size}) & 3ULL)) : 0;"
    )
    .unwrap();
    writeln!(out, "        const U data=store ? ({req_wdata}) : 0;").unwrap();
    writeln!(out, "        const U off=addr - {}ULL;", b.dram_base).unwrap();
    writeln!(
        out,
        "        if (valid && __builtin_expect(((addr & (n - 1)) || off > len - n), 0)) {{ rc=1; break; }}"
    )
    .unwrap();
    writeln!(
        out,
        "        const U response=valid ? (store ? 0 : syl_ram_get(ram, off, len, n)) : cur_rdata;"
    )
    .unwrap();
    writeln!(out, "        const U error=valid ? 0 : cur_err;").unwrap();

    if full_inputs[b.mem_rdata] != 0 {
        writeln!(out, "        const U v{}=response;", b.mem_rdata + 1).unwrap();
    }
    if full_inputs[b.mem_error] != 0 {
        writeln!(out, "        const U v{}=error;", b.mem_error + 1).unwrap();
    }

    // Emit post-probe root units `probe_insert_at..end` and root exit loads.
    emit_root_range(
        &mut out,
        probe_insert_at..scopes[0].definitions.len(),
        #[cfg(feature = "aot-prefix")]
        &mut memo_checked,
    )?;
    for (load_id, expr) in &scopes[0].exit_loads {
        #[cfg(feature = "aot-prefix")]
        check_id_dom(*load_id, &memo_checked)?;
        writeln!(out, "const U v{load_id}={expr};").unwrap();
    }
    #[cfg(feature = "aot-prefix")]
    for &s in &b.observe_slots() {
        check_id_dom(final_ver[s], &memo_checked)?;
    }
    #[cfg(feature = "aot-prefix")]
    for (slot, &needed) in edge_inputs.iter().enumerate() {
        if needed != 0 && low_published[slot] {
            check_id_dom(final_ver[slot], &memo_checked)?;
        }
    }

    // Acceptance gate: trap exits SlowBefore with zero side effects.
    writeln!(
        out,
        "        if (__builtin_expect(({obs_trap}) & 1ULL, 0)) {{ rc=1; break; }}"
    )
    .unwrap();

    // First visible writes of this iteration: DRAM store, events, staged memos, edge.
    writeln!(
        out,
        "        if (valid && store) {{ syl_ram_put(ram + off, n, data); writes++; }}"
    )
    .unwrap();
    writeln!(out, "        if (timer) {{ SYL_EVT(4, 0, c, 4, ticks, irq); }}").unwrap();
    writeln!(
        out,
        "        if (valid) {{ bus++; SYL_EVT(8, 0, c, 1, addr, n, store, data, response, error); }}"
    )
    .unwrap();
    writeln!(out, "        if (({obs_retire}) & 1ULL) {{").unwrap();
    writeln!(
        out,
        "            const U mode=({obs_mode}) & 3ULL, pc=({obs_pc}), insn=({obs_insn}) & 4294967295ULL;"
    )
    .unwrap();
    writeln!(out, "            ret++;").unwrap();
    writeln!(out, "            const U virgin=!(first & (1ULL << mode));").unwrap();
    writeln!(out, "            if (__builtin_expect(virgin, 0)) {{").unwrap();
    writeln!(out, "                first |= 1ULL << mode;").unwrap();
    writeln!(
        out,
        "                io[11 + mode * 3]=c; io[12 + mode * 3]=pc; io[13 + mode * 3]=insn;"
    )
    .unwrap();
    writeln!(out, "            }}").unwrap();
    writeln!(
        out,
        "            SYL_EVT(7, virgin || ret % 1000000 == 0, c, 2, pc, mode, insn, ({obs_rd}) & 31ULL, ({obs_data}));"
    )
    .unwrap();
    writeln!(out, "        }}").unwrap();

    #[cfg(feature = "aot-prefix")]
    for mp in &memo_plans {
        if mp.mode != MemoMode::Direct {
            writeln!(
                out,
                "        if (view_{} == pending_{}) syl_copy_words(p + {}, pending_{}, {});",
                mp.memo_idx, mp.memo_idx, mp.offset, mp.memo_idx, mp.total_words
            )
            .unwrap();
        }
    }

    writeln!(
        out,
        "        cur_ticks=ticks; cur_irq=irq; cur_rdata=response; cur_err=error;"
    )
    .unwrap();
    out.push_str(&edge_buf);
    writeln!(out, "        ++done;").unwrap();
    if b.ticks_div == 1 {
        writeln!(out, "        ++tick_q;").unwrap();
    } else if b.ticks_div <= u32::MAX as u64 {
        writeln!(
            out,
            "        if (++tick_r == {}U) {{ tick_r=0; ++tick_q; }}",
            b.ticks_div
        )
        .unwrap();
    } else {
        writeln!(
            out,
            "        if (++tick_r == {}ULL) {{ tick_r=0; ++tick_q; }}",
            b.ticks_div
        )
        .unwrap();
    }
    writeln!(
        out,
        "        if (__builtin_expect(f != UINT64_MAX, 0)) {{ io[23]=f; rc=3; break; }}"
    )
    .unwrap();
    writeln!(out, "    }}").unwrap();
    writeln!(out, "finish:").unwrap();
    writeln!(
        out,
        "    if (done) {{ p[{}]=0; p[{}]=cur_ticks; p[{}]=cur_irq; p[{}]=cur_rdata; p[{}]=cur_err; }}",
        b.rst, b.ticks, b.irq, b.mem_rdata, b.mem_error
    )
    .unwrap();
    writeln!(out, "    if (!rc && !((start + done) & 65535)) rc=4;").unwrap();
    writeln!(
        out,
        "    io[3]=done; io[5]=h; io[6]=bus; io[7]=writes; io[8]=ret; io[10]=first;"
    )
    .unwrap();
    writeln!(
        out,
        "    io[24]=cur_irq; io[37]=cur_rdata; io[38]=cur_err; io[39]=cur_ticks;"
    )
    .unwrap();
    writeln!(out, "    return rc;\n}}\n#undef SYL_EVT").unwrap();
    out.push_str(
        r#"static __attribute__((noinline, cold, section(".text.cold"))) uint32_t syl_run_trace(
 U * __restrict p, uint8_t * __restrict ram, U len, U * __restrict io,
 U budget, SylEventFn sink, void *ctx) {
    return syl_run_core(p, ram, len, io, budget, sink, ctx, 1);
}
__attribute__((visibility("default"), aligned(64), section(".text.hot"))) uint32_t syl_run_v1(
 U * __restrict p, uint8_t * __restrict ram, U len, U * __restrict io,
 U budget, SylEventFn sink, void *ctx) {
    if (__builtin_expect(sink != 0, 0)) return syl_run_trace(p, ram, len, io, budget, sink, ctx);
    return syl_run_core(p, ram, len, io, budget, 0, 0, 0);
}
"#,
    );

    c.push_str(&out);
    Ok(())
}
