//! Between the last complete settle and commit, the only input that
//! changes is the clock. Reuse settled wires across this one boundary.
use super::{FastOp, FastProgram, liveness};

#[cfg(test)]
mod tests;

pub(super) fn plan(p: &FastProgram, inputs: &mut [u64], outputs: &mut [u64]) -> Vec<FastOp> {
    let mut edge = liveness::trace(p.edge.iter(), inputs);
    #[cfg(feature = "jit-edgecut-stats")]
    let before = liveness::trace(p.comb.iter(), &mut outputs.to_vec()).len();
    let mut kept = Vec::new();
    if let Some(clk) = p.clock.filter(|_| p.clock_used_in_comb) {
        // The top clock is an external input. Separate direct edge reads
        // from clock fanout through the combinational cone.
        let mut roots = inputs.to_vec();
        roots[clk] = 0;
        let high = liveness::trace(p.comb.iter(), &mut roots);
        if roots[clk] & 1 != 0 {
            let stable = stable_wires(&p.comb, &p.signals, clk, p.slots);
            let remaining = p
                .comb
                .iter()
                .filter(|op| !op.dst().is_some_and(|s| stable[s]));
            kept = liveness::trace(remaining, inputs);
            for (slot, save) in stable.into_iter().enumerate() {
                if save {
                    outputs[slot] |= inputs[slot];
                }
            }
        }
        #[cfg(feature = "jit-edgecut-stats")]
        eprintln!(
            "clock_reads={} high_reads={} root_bit={} direct={} high_ops={} retained={} edge_ops={}",
            p.comb
                .iter()
                .filter(|op| op.operands().contains(&Some(clk)))
                .count(),
            high.iter()
                .filter(|op| op.operands().contains(&Some(clk)))
                .count(),
            roots[clk] & 1,
            edge.iter()
                .filter(|op| op.operands().contains(&Some(clk)))
                .count(),
            high.len(),
            kept.len(),
            edge.len()
        );
        drop(high);
    }
    if kept.is_empty() {
        for (output, &input) in outputs.iter_mut().zip(inputs.iter()) {
            *output |= input;
        }
    } else {
        kept.append(&mut edge);
        edge = kept;
    }
    #[cfg(feature = "jit-edgecut-stats")]
    eprintln!(
        "clock_used={} low_before={before} low_after={}",
        p.clock_used_in_comb,
        liveness::trace(p.comb.iter(), &mut outputs.to_vec()).len()
    );
    edge
}

// Propagate dependence by definition, including the old word of a merge.
// A fixed wire is safe to publish only when there is a single definition
// and no consumer of the pre-definition value. Temporary slots may be
// reused across assignments, so never cross the boundary on those slots.
fn stable_wires(comb: &[FastOp], signals: &[(usize, u32)], clk: usize, slots: usize) -> Vec<bool> {
    let mut stable = vec![false; slots];
    for &(base, width) in signals {
        stable[base..base + width.div_ceil(64) as usize].fill(true);
    }
    let mut dependent = vec![false; slots];
    dependent[clk] = true;
    let mut defined = vec![false; slots];
    for &op in comb {
        let dst = op.dst();
        let mut changes = false;
        for src in op.operands().into_iter().flatten() {
            changes |= dependent[src];
            if Some(src) != dst && !defined[src] {
                stable[src] = false;
            }
        }
        if let Some(s) = dst {
            stable[s] &= !defined[s] && !changes && s != clk;
            defined[s] = true;
            dependent[s] = changes;
        }
    }
    for (save, written) in stable.iter_mut().zip(defined) {
        *save &= written;
    }
    stable
}
