//! Opt-in Linux experiment. The cache is an executable trust boundary, like
//! Cargo's target directory. Only use a process-owner-private local directory.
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
    ffi::{CStr, CString},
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

pub(super) struct Library(*mut libc::c_void);
impl Drop for Library {
    fn drop(&mut self) {
        // SAFETY: sole owner of the handle. Phase pointers never escape the stepper.
        unsafe {
            libc::dlclose(self.0);
        }
    }
}

impl Library {
    fn phase(&self, symbol: &CStr) -> Result<Phase, RuntimeError> {
        // SAFETY: valid handle and static NUL-terminated symbol.
        let p = unsafe { libc::dlsym(self.0, symbol.as_ptr()) };
        if p.is_null() {
            return Err(invalid(format!("missing {symbol:?}")));
        }
        // SAFETY: only the phase uint64_t(uint64_t*) entry points
        // (syl_requests, syl_full, syl_ico, syl_edge) are requested.
        Ok(unsafe { std::mem::transmute::<*mut libc::c_void, Phase>(p) })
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

pub(super) fn compile(
    dir: &Path,
    p: &FastProgram,
    requests: Option<&[u64]>,
    outputs: &[u64],
    edge_ops: &[FastOp],
    edge_inputs: &[u64],
    state: &[u64],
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
    let mut settle = |name, published: &[u64]| {
        let mut inputs = published.to_vec();
        let ops = liveness::trace(p.comb.iter(), &mut inputs);
        // The dedicated FastProgram constant is outside all RAM and signal slots.
        // As in the JIT, an omitted live-in reads the literal zero (v0).
        #[cfg(feature = "jit-const-zero")]
        {
            inputs[p.zero_slot] = 0;
        }
        emit::phase_with_masks(&mut source, name, &ops, &inputs, published, &slot_masks)
    };
    if let Some(words) = requests {
        settle("syl_requests", words);
    }
    let full_probe_len = liveness::trace(p.comb.iter(), &mut outputs.to_vec()).len();
    let ico_plan = plan_ico(p, outputs, full_probe_len);
    let memo_words = if let Some(ref plan) = ico_plan {
        let words = settle("syl_full", &plan.full_outputs);
        emit::phase_with_masks(
            &mut source,
            "syl_ico",
            &plan.ops,
            &plan.inputs,
            &plan.tainted_outputs,
            &slot_masks,
        );
        words
    } else {
        settle("syl_full", outputs)
    };
    emit::phase_with_masks(
        &mut source,
        "syl_edge",
        edge_ops,
        edge_inputs,
        state,
        &slot_masks,
    );
    let (library, bytes) = load(dir, &source)?;
    #[cfg(feature = "aot-prefix")]
    eprintln!("cpu-aot prefix=true memo_words={memo_words}");
    let (ico, ico_signals) = match ico_plan {
        Some(plan) => (Some(library.phase(c"syl_ico")?), plan.signals),
        None => (None, Vec::new()),
    };
    Ok(Program {
        requests: requests
            .map(|_| library.phase(c"syl_requests"))
            .transpose()?,
        full: library.phase(c"syl_full")?,
        ico,
        ico_signals,
        edge: library.phase(c"syl_edge")?,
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
    let bytes = sections
        .lines()
        .find_map(|line| {
            let mut f = line.split_whitespace();
            if f.next()? != ".text" {
                return None;
            }
            f.next()?.parse::<usize>().ok()
        })
        .filter(|&n| n > 0)
        .ok_or_else(|| invalid("missing .text"))?;
    let name = CString::new(so.as_os_str().as_encoded_bytes()).map_err(invalid)?;
    // SAFETY: generated artifact in a trusted cache with local compiler and source.
    let handle = unsafe { libc::dlopen(name.as_ptr(), libc::RTLD_LOCAL | libc::RTLD_NOW) };
    if handle.is_null() {
        return Err(invalid(format!("dlopen failed for {so:?}")));
    }
    let library = Library(handle);
    eprintln!(
        "cpu-aot cache_hit={hit} path={path:?} sha256={digest} object_bytes={} text_bytes={bytes} edgecut={} zero={} part_select={} truncated_shr={} cone={} command={cc} {}",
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
