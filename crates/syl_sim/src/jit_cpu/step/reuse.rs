//! Cut the response schedule at unique definitions in the request cone.
use super::*;

pub(super) struct Cache {
    pub phase: Phase,
    pub guard: Vec<u64>,
    pub pending: Option<bool>,
    pub counts: (u64, u64),
}

/// Keep the definition order of every temporary. Only a fixed signal with
/// one writer and no earlier read can be replaced by its final plane value.
/// Gather is safe because storage cannot change between the two settles.
pub(super) fn compile(
    module: &mut JITModule,
    bytes: &mut usize,
    p: &FastProgram,
    requests: &mut [u64],
    outputs: &[u64],
    options: JitStepOptions,
) -> Result<(FuncId, Vec<u64>), RuntimeError> {
    let mut fixed = vec![false; p.slots];
    for &(base, width) in &p.signals {
        fixed[base..base + width.div_ceil(64) as usize].fill(true);
    }
    let mut written = vec![false; p.slots];
    for op in &p.comb {
        for slot in op.operands().into_iter().flatten() {
            if !written[slot] {
                fixed[slot] = false;
            }
        }
        if let Some(slot) = op.dst() {
            if written[slot] {
                fixed[slot] = false;
            }
            written[slot] = true;
        }
    }
    let mut cached = vec![false; p.slots];
    for op in liveness::trace(p.comb.iter(), &mut requests.to_vec()) {
        if let Some(slot) = op.dst() {
            cached[slot] = fixed[slot];
        }
    }
    let mut inputs = outputs.to_vec();
    let remaining = p
        .comb
        .iter()
        .filter(|op| !op.dst().is_some_and(|s| cached[s]));
    let ops = liveness::trace(remaining, &mut inputs);
    // Only the cut needed by response consumers crosses the phase boundary.
    // Trace again because these consumers can need additional bits of a word.
    for (slot, keep) in cached.into_iter().enumerate() {
        if keep {
            requests[slot] |= inputs[slot];
        }
    }
    let mut guard = requests.to_vec();
    liveness::trace(p.comb.iter(), &mut guard);
    let id = emit(module, bytes, &ops, &inputs, outputs, options, false)?;
    Ok((id, guard))
}
