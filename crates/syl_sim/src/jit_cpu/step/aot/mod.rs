//! Opt-in Linux experiment. The cache is an executable trust boundary, like
//! Cargo's target directory. Only use a process-owner-private local directory.
pub(super) mod batch;
#[cfg(any(feature = "aot-cone", feature = "aot-prefix"))]
mod cone;
mod edge_opt;
mod emit;
#[cfg(test)]
mod tests;

use super::{FastOp, Phase, RuntimeError, liveness};
use crate::FastProgram;
use sha2::{Digest, Sha256};
use std::{
    ffi::{CStr, CString, c_void},
    fs,
    os::unix::fs::MetadataExt,
    path::Path,
    process::Command,
};

fn compiler() -> &'static str {
    if Path::new("/usr/bin/clang").is_file() {
        "/usr/bin/clang"
    } else {
        "/usr/bin/gcc"
    }
}

const FLAGS: &[&str] = &[
    "-std=gnu11",
    "-O3",
    "-march=native",
    "-fPIC",
    "-shared",
    "-fno-plt",
    "-fno-semantic-interposition",
    "-fno-stack-protector",
    "-nostdlib",
    "-fvisibility=hidden",
    "-o",
    "model.so",
    "model.c",
];
fn invalid(e: impl std::fmt::Display) -> RuntimeError {
    RuntimeError::Invalid(format!("cpu-aot: {e}"))
}

fn output(command: &mut Command) -> Result<String, RuntimeError> {
    let result = command.output().map_err(invalid)?;
    if !result.status.success() {
        return Err(invalid(format!(
            "{command:?} failed ({}): {}",
            result.status,
            String::from_utf8_lossy(&result.stderr)
        )));
    }
    String::from_utf8(result.stdout).map_err(invalid)
}

const THP_SLAB_SIZE: usize = 2 << 20;

struct ThpSlab {
    ptr: *mut c_void,
    max_end: usize,
    dli_fbase: usize,
    exec_ranges: Vec<(usize, usize)>,
}

fn read_u16_le(bytes: &[u8], off: usize) -> Option<u16> {
    let end = off.checked_add(2)?;
    Some(u16::from_le_bytes(bytes.get(off..end)?.try_into().ok()?))
}

fn read_u32_le(bytes: &[u8], off: usize) -> Option<u32> {
    let end = off.checked_add(4)?;
    Some(u32::from_le_bytes(bytes.get(off..end)?.try_into().ok()?))
}

fn read_u64_le(bytes: &[u8], off: usize) -> Option<u64> {
    let end = off.checked_add(8)?;
    Some(u64::from_le_bytes(bytes.get(off..end)?.try_into().ok()?))
}

fn read_i64_le(bytes: &[u8], off: usize) -> Option<i64> {
    let end = off.checked_add(8)?;
    Some(i64::from_le_bytes(bytes.get(off..end)?.try_into().ok()?))
}

/// Attempt to copy a relocation-free, zero-based shared object into a single
/// 2 MiB-aligned anonymous THP executable slab so physical hugepages eliminate
/// 4KB L1I UTAG aliasing and ITLB misses. Returns `None` to fall back cleanly
/// to `dlopen`.
fn try_map_thp_slab(handle: *mut c_void, object: &[u8]) -> Option<ThpSlab> {
    if object.len() < 64 || &object[0..4] != b"\x7fELF" || object[4] != 2 || object[5] != 1 {
        return None;
    }
    let e_phoff = read_u64_le(object, 32)? as usize;
    let e_shoff = read_u64_le(object, 40)? as usize;
    let e_phentsize = read_u16_le(object, 54)? as usize;
    let e_phnum = read_u16_le(object, 56)? as usize;
    let e_shentsize = read_u16_le(object, 58)? as usize;
    let e_shnum = read_u16_le(object, 60)? as usize;
    if e_phentsize != 56 || e_phnum == 0 {
        return None;
    }

    // Reject if any relocation section exists.
    if e_shoff != 0 && e_shnum > 0 {
        if e_shentsize != 64 {
            return None;
        }
        for idx in 0..e_shnum {
            let off = e_shoff.checked_add(idx.checked_mul(e_shentsize)?)?;
            let sh_type = read_u32_le(object, off.checked_add(4)?)?;
            let sh_size = read_u64_le(object, off.checked_add(32)?)?;
            // SHT_RELA=4, SHT_REL=9, SHT_RELR=19
            if matches!(sh_type, 4 | 9 | 19) && sh_size > 0 {
                return None;
            }
        }
    }

    let mut loads = Vec::new();
    let mut exec_ranges = Vec::new();
    for idx in 0..e_phnum {
        let off = e_phoff.checked_add(idx.checked_mul(e_phentsize)?)?;
        let p_type = read_u32_le(object, off)?;
        let p_flags = read_u32_le(object, off.checked_add(4)?)?;
        let p_offset = read_u64_le(object, off.checked_add(8)?)? as usize;
        let p_vaddr = read_u64_le(object, off.checked_add(16)?)? as usize;
        let p_filesz = read_u64_le(object, off.checked_add(32)?)? as usize;
        let p_memsz = read_u64_le(object, off.checked_add(40)?)? as usize;
        match p_type {
            // PT_LOAD
            1 => {
                if p_filesz > p_memsz {
                    return None;
                }
                let file_end = p_offset.checked_add(p_filesz)?;
                if file_end > object.len() {
                    return None;
                }
                let vaddr_file_end = p_vaddr.checked_add(p_filesz)?;
                let vaddr_end = p_vaddr.checked_add(p_memsz)?;
                if p_flags & 1 != 0 && p_filesz > 0 {
                    exec_ranges.push((p_vaddr, vaddr_file_end));
                }
                loads.push((p_offset, p_vaddr, p_filesz, vaddr_end));
            }
            // PT_DYNAMIC
            2 => {
                let dyn_end = p_offset.checked_add(p_filesz)?;
                if dyn_end > object.len() {
                    return None;
                }
                let mut cur = p_offset;
                while cur.checked_add(16)? <= dyn_end {
                    let d_tag = read_i64_le(object, cur)?;
                    if d_tag == 0 {
                        break;
                    }
                    // Reject DT_RELA(7), DT_INIT(12), DT_REL(17), DT_JMPREL(23),
                    // DT_INIT_ARRAY(25), DT_RELR(36).
                    if matches!(d_tag, 7 | 12 | 17 | 23 | 25 | 36) {
                        return None;
                    }
                    cur = cur.checked_add(16)?;
                }
            }
            _ => {}
        }
    }
    if loads.is_empty() || exec_ranges.is_empty() {
        return None;
    }

    let base_vaddr = loads.iter().map(|&(_, v, _, _)| v).min()? & !4095usize;
    if base_vaddr != 0 {
        return None;
    }
    let max_end = loads.iter().map(|&(_, _, _, e)| e).max()?;
    if max_end > THP_SLAB_SIZE {
        return None;
    }

    // Resolve load bias via dladdr on syl_full.
    // SAFETY: valid dlopen handle and static NUL-terminated symbol.
    let probe_sym = unsafe { libc::dlsym(handle, c"syl_full".as_ptr()) };
    if probe_sym.is_null() {
        return None;
    }
    let mut info: libc::Dl_info = unsafe { std::mem::zeroed() };
    // SAFETY: probe_sym is a valid symbol address in handle.
    if unsafe { libc::dladdr(probe_sym, &mut info) } == 0 || info.dli_fbase.is_null() {
        return None;
    }
    let dli_fbase = info.dli_fbase as usize;
    let probe_vaddr = (probe_sym as usize).checked_sub(dli_fbase)?;
    if probe_vaddr >= max_end
        || !exec_ranges
            .iter()
            .any(|&(lo, hi)| probe_vaddr >= lo && probe_vaddr < hi)
    {
        return None;
    }

    // Allocate 4 MiB anonymous RW region and trim to an exact 2 MiB-aligned 2 MiB slab.
    // SAFETY: standard anonymous private mmap.
    let raw = unsafe {
        libc::mmap(
            std::ptr::null_mut(),
            THP_SLAB_SIZE * 2,
            libc::PROT_READ | libc::PROT_WRITE,
            libc::MAP_PRIVATE | libc::MAP_ANONYMOUS,
            -1,
            0,
        )
    };
    if raw == libc::MAP_FAILED {
        return None;
    }
    let raw_addr = raw as usize;
    let aligned_addr = (raw_addr + THP_SLAB_SIZE - 1) & !(THP_SLAB_SIZE - 1);
    let lead = aligned_addr - raw_addr;
    let trail = (raw_addr + THP_SLAB_SIZE * 2) - (aligned_addr + THP_SLAB_SIZE);
    // SAFETY: trimming disjoint leading/trailing page-aligned subranges of `raw`.
    unsafe {
        if lead > 0 {
            libc::munmap(raw, lead);
        }
        if trail > 0 {
            libc::munmap((aligned_addr + THP_SLAB_SIZE) as *mut c_void, trail);
        }
    }
    let slab = aligned_addr as *mut c_void;
    // SAFETY: valid 2 MiB-aligned anonymous mapping.
    unsafe {
        libc::madvise(slab, THP_SLAB_SIZE, libc::MADV_HUGEPAGE);
    }
    for (p_offset, p_vaddr, p_filesz, _) in loads {
        if p_filesz == 0 {
            continue;
        }
        // SAFETY: `base_vaddr == 0`, `p_vaddr + p_filesz <= max_end <= THP_SLAB_SIZE`,
        // and `p_offset + p_filesz <= object.len()`.
        unsafe {
            std::ptr::copy_nonoverlapping(
                object.as_ptr().add(p_offset),
                (slab as *mut u8).add(p_vaddr),
                p_filesz,
            );
        }
    }
    // SAFETY: slab is valid, 2 MiB-aligned, and contains relocation-free PIC code.
    if unsafe { libc::mprotect(slab, THP_SLAB_SIZE, libc::PROT_READ | libc::PROT_EXEC) } != 0 {
        unsafe {
            libc::munmap(slab, THP_SLAB_SIZE);
        }
        return None;
    }
    Some(ThpSlab {
        ptr: slab,
        max_end,
        dli_fbase,
        exec_ranges,
    })
}

pub(super) struct Library {
    handle: *mut c_void,
    slab: Option<ThpSlab>,
}

impl Drop for Library {
    fn drop(&mut self) {
        // SAFETY: sole owner of the slab and dlopen handle. Entry pointers never escape.
        unsafe {
            if let Some(slab) = self.slab.take() {
                libc::munmap(slab.ptr, THP_SLAB_SIZE);
            }
            libc::dlclose(self.handle);
        }
    }
}

impl Library {
    fn symbol(&self, symbol: &CStr) -> Result<*mut c_void, RuntimeError> {
        // SAFETY: valid handle and static NUL-terminated symbol.
        let p = unsafe { libc::dlsym(self.handle, symbol.as_ptr()) };
        if p.is_null() {
            return Err(invalid(format!("missing {symbol:?}")));
        }
        if let Some(slab) = &self.slab
            && let Some(vaddr) = (p as usize).checked_sub(slab.dli_fbase)
            && vaddr < slab.max_end
            && slab
                .exec_ranges
                .iter()
                .any(|&(lo, hi)| vaddr >= lo && vaddr < hi)
        {
            return Ok((slab.ptr as usize + vaddr) as *mut c_void);
        }
        Ok(p)
    }

    fn phase(&self, symbol: &CStr) -> Result<Phase, RuntimeError> {
        let p = self.symbol(symbol)?;
        // SAFETY: only the phase uint64_t(uint64_t*) entry points
        // (syl_requests, syl_full, syl_ico, syl_edge) are requested.
        Ok(unsafe { std::mem::transmute::<*mut c_void, Phase>(p) })
    }

    fn batch(&self) -> Result<batch::BatchRunFn, RuntimeError> {
        let p = self.symbol(c"syl_run_v1")?;
        // SAFETY: syl_run_v1 is generated with the exact BatchRunFn C ABI.
        Ok(unsafe { std::mem::transmute::<*mut c_void, batch::BatchRunFn>(p) })
    }
}

fn target_fingerprint(cc: &str, version: &str) -> Result<String, RuntimeError> {
    if version.contains("clang") {
        let result = Command::new(cc)
            .args(["-march=native", "-###", "-E", "-x", "c", "/dev/null"])
            .output()
            .map_err(invalid)?;
        if !result.status.success() {
            return Err(invalid(format!(
                "{cc} -march=native -### failed ({}): {}",
                result.status,
                String::from_utf8_lossy(&result.stderr)
            )));
        }
        let stderr = String::from_utf8(result.stderr).map_err(invalid)?;
        let mut tokens = Vec::new();
        let mut iter = stderr.split_whitespace();
        while let Some(tok) = iter.next() {
            let unquoted = tok.trim_matches('"');
            if (unquoted == "-target-cpu" || unquoted == "-target-feature")
                && let Some(val) = iter.next()
            {
                tokens.push(format!("{unquoted} {}", val.trim_matches('"')));
            }
        }
        if tokens.is_empty() {
            return Err(invalid("missing clang target fingerprint"));
        }
        Ok(tokens.join("\n"))
    } else {
        output(Command::new(cc).args(["-march=native", "-Q", "--help=target"]))
    }
}

pub(super) struct Program {
    pub library: Library,
    pub requests: Option<Phase>,
    pub full: Phase,
    pub ico: Option<Phase>,
    pub ico_signals: Vec<bool>,
    pub edge: Phase,
    pub batch: Option<batch::BatchRunFn>,
    pub bytes: usize,
    pub memo_words: usize,
}

struct IcoPlan {
    ops: Vec<FastOp>,
    inputs: Vec<u64>,
    tainted_outputs: Vec<u64>,
    full_outputs: Vec<u64>,
    signals: Vec<bool>,
}

fn try_ico_subset(
    p: &FastProgram,
    outputs: &[u64],
    selected_sigs: &[usize],
) -> Option<(Vec<FastOp>, Vec<u64>, Vec<u64>, Vec<u64>)> {
    if selected_sigs.is_empty() {
        return None;
    }
    let mut dependent = vec![false; p.slots];
    for &sig_idx in selected_sigs {
        let (base, width) = p.signals[sig_idx];
        dependent[base..base + width.div_ceil(64) as usize].fill(true);
    }
    let mut stable = vec![false; p.slots];
    for &(base, width) in &p.signals {
        stable[base..base + width.div_ceil(64) as usize].fill(true);
    }
    for (sig_idx, &is_input) in p.inputs.iter().enumerate() {
        if is_input {
            let (base, width) = p.signals[sig_idx];
            stable[base..base + width.div_ceil(64) as usize].fill(false);
        }
    }
    if let Some(clk) = p.clock {
        stable[clk] = false;
    }
    let mut defined = vec![false; p.slots];
    for &op in &p.comb {
        let dst = op.dst();
        let mut changes = false;
        for src in op.operands().into_iter().flatten() {
            changes |= dependent[src];
            if !defined[src] {
                stable[src] = false;
            }
        }
        if let Some(s) = dst {
            let is_merge = matches!(op, FastOp::Bits { merge: true, .. });
            stable[s] &= !defined[s] && !changes && !is_merge;
            defined[s] = true;
            dependent[s] = changes;
        }
    }
    for (save, &written) in stable.iter_mut().zip(&defined) {
        *save &= written;
    }
    let tainted_outputs: Vec<u64> = outputs
        .iter()
        .enumerate()
        .map(|(s, &mask)| if dependent[s] { mask } else { 0 })
        .collect();
    let mut ico_inputs = tainted_outputs.clone();
    let ico_ops = liveness::trace(
        p.comb
            .iter()
            .filter(|op| !op.dst().is_some_and(|s| stable[s])),
        &mut ico_inputs,
    );
    #[cfg(feature = "jit-const-zero")]
    {
        ico_inputs[p.zero_slot] = 0;
    }
    if ico_ops.is_empty() {
        return None;
    }
    // Every non-stable live-in needed by syl_ico must never be overwritten by syl_full.
    if !ico_inputs
        .iter()
        .enumerate()
        .all(|(s, &mask)| mask == 0 || stable[s] || !defined[s])
    {
        return None;
    }
    let mut full_outputs = outputs.to_vec();
    for (s, &is_stable) in stable.iter().enumerate() {
        if is_stable {
            full_outputs[s] |= ico_inputs[s];
        }
    }
    Some((ico_ops, ico_inputs, tainted_outputs, full_outputs))
}

fn taint_ops(p: &FastProgram, sig_idx: usize) -> Vec<u64> {
    let mut dep = vec![false; p.slots];
    let (base, width) = p.signals[sig_idx];
    dep[base..base + width.div_ceil(64) as usize].fill(true);
    let words = p.comb.len().div_ceil(64);
    let mut bits = vec![0u64; words];
    for (i, &op) in p.comb.iter().enumerate() {
        let mut changes = false;
        for src in op.operands().into_iter().flatten() {
            changes |= dep[src];
        }
        if let Some(s) = op.dst() {
            dep[s] = changes;
            if changes {
                bits[i / 64] |= 1u64 << (i % 64);
            }
        }
    }
    bits
}

fn bitset_count(bits: &[u64]) -> usize {
    bits.iter().map(|w| w.count_ones() as usize).sum()
}

fn bitset_union_count(a: &[u64], b: &[u64]) -> usize {
    a.iter()
        .zip(b)
        .map(|(&x, &y)| (x | y).count_ones() as usize)
        .sum()
}

fn plan_ico(p: &FastProgram, outputs: &[u64], full_probe_len: usize) -> Option<IcoPlan> {
    let all_inputs: Vec<usize> = p
        .inputs
        .iter()
        .enumerate()
        .filter_map(|(sig_idx, &is_input)| {
            if !is_input {
                return None;
            }
            let (base, _) = p.signals[sig_idx];
            (Some(base) != p.clock).then_some(sig_idx)
        })
        .collect();
    if all_inputs.is_empty() {
        return None;
    }
    let make_plan = |sigs: &[usize],
                     (ops, inputs, tainted_outputs, full_outputs): (
        Vec<FastOp>,
        Vec<u64>,
        Vec<u64>,
        Vec<u64>,
    )| {
        let mut signals = vec![false; p.signals.len()];
        for &s in sigs {
            signals[s] = true;
        }
        IcoPlan {
            ops,
            inputs,
            tainted_outputs,
            full_outputs,
            signals,
        }
    };
    if let Some(res) = try_ico_subset(p, outputs, &all_inputs)
        && res.0.len() * 3 < full_probe_len
    {
        return Some(make_plan(&all_inputs, res));
    }
    if all_inputs.len() <= 1 {
        return None;
    }
    // When all inputs combined exceed the size budget (typically due to reset/boot
    // ports or disjoint input clusters), find the densest input cluster sharing a
    // compact combinational cone (< full_probe_len / 5) to keep total .text in L1I.
    const MAX_ICO_SEEDS: usize = 32;
    let max_ops = full_probe_len / 5;
    if max_ops == 0 {
        return None;
    }
    let taints: Vec<Vec<u64>> = all_inputs.iter().map(|&sig| taint_ops(p, sig)).collect();
    let mut seeds: Vec<usize> = (0..all_inputs.len())
        .filter(|&i| bitset_count(&taints[i]) < max_ops)
        .collect();
    if seeds.len() > MAX_ICO_SEEDS {
        seeds.sort_by_key(|&i| bitset_count(&taints[i]));
        seeds.truncate(MAX_ICO_SEEDS);
    }
    let mut best: Option<((usize, u32, std::cmp::Reverse<usize>), IcoPlan)> = None;
    for &seed in &seeds {
        let mut union = taints[seed].clone();
        let mut picked = vec![false; all_inputs.len()];
        picked[seed] = true;
        let mut chosen = vec![all_inputs[seed]];
        loop {
            let mut next_idx = None;
            let mut next_cnt = usize::MAX;
            for &j in &seeds {
                if picked[j] {
                    continue;
                }
                let cnt = bitset_union_count(&union, &taints[j]);
                if cnt < next_cnt {
                    next_cnt = cnt;
                    next_idx = Some(j);
                }
            }
            let Some(j) = next_idx else {
                break;
            };
            if next_cnt >= max_ops {
                break;
            }
            let mut candidate = chosen.clone();
            candidate.push(all_inputs[j]);
            if let Some(res) = try_ico_subset(p, outputs, &candidate)
                && res.0.len() < max_ops
            {
                picked[j] = true;
                chosen = candidate;
                for (u, &t) in union.iter_mut().zip(&taints[j]) {
                    *u |= t;
                }
            } else {
                picked[j] = true;
            }
        }
        if let Some(res) = try_ico_subset(p, outputs, &chosen)
            && res.0.len() < max_ops
        {
            let width_sum: u32 = chosen.iter().map(|&s| p.signals[s].1).sum();
            let score = (chosen.len(), width_sum, std::cmp::Reverse(res.0.len()));
            if best.as_ref().is_none_or(|(old, _)| score > *old) {
                best = Some((score, make_plan(&chosen, res)));
            }
        }
    }
    best.map(|(_, plan)| plan)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn compile(
    dir: &Path,
    p: &FastProgram,
    requests: Option<&[u64]>,
    outputs: &[u64],
    edge_ops: &[FastOp],
    edge_inputs: &[u64],
    state: &[u64],
    batch_binding: Option<&batch::ValidatedBinding>,
) -> Result<Program, RuntimeError> {
    let mut slot_masks = vec![u64::MAX; p.slots];
    for &(base, width) in &p.signals {
        if width > 0 {
            let rem = width % 64;
            if rem != 0 {
                slot_masks[base + (width / 64) as usize] = u64::MAX >> (64 - rem);
            }
        }
    }
    #[cfg(feature = "jit-const-zero")]
    {
        slot_masks[p.zero_slot] = 0;
    }
    let mut source = String::from(emit::HEADER);
    // Record the selected schedule even when both plans happen to emit the
    // same operations. The full source, including this marker, keys the cache.
    #[cfg(feature = "jit-edgecut")]
    source.push_str("/* jit-edgecut */\n");
    #[cfg(feature = "aot-cone")]
    cone::write_header(&mut source);
    let trace_comb = |published: &[u64]| -> (Vec<FastOp>, Vec<u64>) {
        let mut inputs = published.to_vec();
        let ops = liveness::trace(p.comb.iter(), &mut inputs);
        // The dedicated FastProgram constant is outside all RAM and signal slots.
        // As in the JIT, an omitted live-in reads the literal zero (v0).
        #[cfg(feature = "jit-const-zero")]
        {
            inputs[p.zero_slot] = 0;
        }
        (ops, inputs)
    };
    let phase_attrs = if batch_binding.is_some() {
        emit::COLD_PHASE_ATTRS
    } else {
        emit::DEFAULT_PHASE_ATTRS
    };
    if let Some(words) = requests {
        let (ops, inputs) = trace_comb(words);
        emit::phase_with_masks_attrs(
            &mut source,
            "syl_requests",
            phase_attrs,
            &ops,
            &inputs,
            words,
            &slot_masks,
        );
    }
    let full_probe_len = liveness::trace(p.comb.iter(), &mut outputs.to_vec()).len();
    let ico_plan = plan_ico(p, outputs, full_probe_len);
    let full_outputs: &[u64] = ico_plan
        .as_ref()
        .map_or(outputs, |plan| plan.full_outputs.as_slice());
    let (full_ops, full_inputs) = trace_comb(full_outputs);
    #[cfg(any(feature = "aot-cone", feature = "aot-prefix"))]
    let (memo_words, full_plan) = emit::phase_with_masks_and_plan_attrs(
        &mut source,
        "syl_full",
        phase_attrs,
        &full_ops,
        &full_inputs,
        full_outputs,
        &slot_masks,
    );
    #[cfg(not(any(feature = "aot-cone", feature = "aot-prefix")))]
    let memo_words = emit::phase_with_masks_attrs(
        &mut source,
        "syl_full",
        phase_attrs,
        &full_ops,
        &full_inputs,
        full_outputs,
        &slot_masks,
    );
    if let Some(ref plan) = ico_plan {
        emit::phase_with_masks_attrs(
            &mut source,
            "syl_ico",
            phase_attrs,
            &plan.ops,
            &plan.inputs,
            &plan.tainted_outputs,
            &slot_masks,
        );
    }
    emit::phase_with_masks_attrs(
        &mut source,
        "syl_edge",
        phase_attrs,
        edge_ops,
        edge_inputs,
        state,
        &slot_masks,
    );
    if let Some(binding) = batch_binding {
        batch::plan_and_emit(
            &mut source,
            binding,
            p.slots,
            &full_ops,
            &full_inputs,
            full_outputs,
            edge_ops,
            edge_inputs,
            state,
            &slot_masks,
            #[cfg(any(feature = "aot-cone", feature = "aot-prefix"))]
            full_plan.as_ref(),
        )?;
    }
    let (library, bytes) = load(dir, &source)?;
    #[cfg(feature = "aot-prefix")]
    eprintln!("cpu-aot prefix=true memo_words={memo_words}");
    let (ico, ico_signals) = match ico_plan {
        Some(plan) => (Some(library.phase(c"syl_ico")?), plan.signals),
        None => (None, Vec::new()),
    };
    let batch = batch_binding.map(|_| library.batch()).transpose()?;
    Ok(Program {
        requests: requests
            .map(|_| library.phase(c"syl_requests"))
            .transpose()?,
        full: library.phase(c"syl_full")?,
        ico,
        ico_signals,
        edge: library.phase(c"syl_edge")?,
        batch,
        library,
        memo_words,
        bytes,
    })
}

fn load(dir: &Path, source: &str) -> Result<(Library, usize), RuntimeError> {
    let dir = dir.canonicalize().map_err(invalid)?;
    let m = dir.metadata().map_err(invalid)?;
    // SAFETY: geteuid has no preconditions.
    if !m.is_dir() || m.mode() & 0o077 != 0 || m.uid() != unsafe { libc::geteuid() } {
        return Err(invalid(
            "expected private cache directory owned by caller (mode 0700)",
        ));
    }
    let cc = compiler();
    let version = output(Command::new(cc).arg("--version"))?;
    let target = target_fingerprint(cc, &version)?;
    let build = format!("{cc} {}\n{version}\n{target}", FLAGS.join(" "));
    let key = format!(
        "{:x}",
        Sha256::new()
            .chain_update(build.as_bytes())
            .chain_update([0])
            .chain_update(source.as_bytes())
            .finalize()
    );
    let path = dir.join(&key);
    let hit = path.try_exists().map_err(invalid)?;
    if !hit {
        let tmp = tempfile::tempdir_in(&dir).map_err(invalid)?;
        fs::write(tmp.path().join("model.c"), source).map_err(invalid)?;
        fs::write(tmp.path().join("build.txt"), &build).map_err(invalid)?;
        output(Command::new(cc).current_dir(tmp.path()).args(FLAGS))?;
        let object = fs::read(tmp.path().join("model.so")).map_err(invalid)?;
        fs::write(
            tmp.path().join("sha256"),
            format!("{:x}", Sha256::digest(object)),
        )
        .map_err(invalid)?;
        // Atomic publication. If a concurrent builder wins, verify its output too.
        if let Err(e) = fs::rename(tmp.path(), &path)
            && !path.is_dir()
        {
            return Err(invalid(e));
        }
    }
    let so = path.join("model.so");
    let object = fs::read(&so).map_err(invalid)?;
    let digest = format!("{:x}", Sha256::digest(&object));
    if fs::read(path.join("model.c")).map_err(invalid)? != source.as_bytes()
        || fs::read(path.join("build.txt")).map_err(invalid)? != build.as_bytes()
        || fs::read_to_string(path.join("sha256")).map_err(invalid)? != digest
    {
        return Err(invalid("AOT artifact mismatch"));
    }
    let sections = output(Command::new("/usr/bin/size").arg("-A").arg(&so))?;
    let bytes: usize = sections
        .lines()
        .filter_map(|line| {
            let mut f = line.split_whitespace();
            let name = f.next()?;
            if name != ".text" && !name.starts_with(".text.") {
                return None;
            }
            f.next()?.parse::<usize>().ok()
        })
        .sum();
    if bytes == 0 {
        return Err(invalid("missing .text"));
    }
    let name = CString::new(so.as_os_str().as_encoded_bytes()).map_err(invalid)?;
    // SAFETY: generated artifact in a trusted cache with local compiler and source.
    let handle = unsafe { libc::dlopen(name.as_ptr(), libc::RTLD_LOCAL | libc::RTLD_NOW) };
    if handle.is_null() {
        return Err(invalid(format!("dlopen failed for {so:?}")));
    }
    let slab = try_map_thp_slab(handle, &object);
    let thp_slab = slab.is_some();
    let library = Library { handle, slab };
    eprintln!(
        "cpu-aot cache_hit={hit} path={path:?} sha256={digest} object_bytes={} text_bytes={bytes} thp_slab={thp_slab} edgecut={} zero={} part_select={} truncated_shr={} cone={} command={cc} {}",
        object.len(),
        cfg!(feature = "jit-edgecut"),
        cfg!(feature = "jit-const-zero"),
        cfg!(feature = "fast-part-select"),
        cfg!(feature = "fast-truncated-shr"),
        cfg!(feature = "aot-cone"),
        FLAGS.join(" ")
    );
    Ok((library, bytes))
}
