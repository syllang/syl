//! Partition a traced straight-line program. A slot number is not a value ID:
//! the compiler recycles scratch words after each combinational assignment.
use super::*;
use crate::HwBinaryOp as B;
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

#[derive(Default)]
pub(super) struct Boundary {
    pub storage: usize,
    pub live: u64,
    // (dirty bitmap word, observed source mask) -> destination bit set.
    pub users: BTreeMap<(usize, u64), u64>,
}

pub(super) struct Group {
    pub range: Range<usize>,
    // (logical slot, physical plane slot)
    pub loads: Vec<(usize, usize)>,
    pub stores: BTreeMap<usize, Boundary>,
    pub mandatory: bool,
}

pub(super) struct Plan {
    pub ops: Vec<Op>,
    pub groups: Vec<Group>,
    pub roots: BTreeMap<usize, Boundary>,
    pub dirty: usize,
    pub ready: usize,
}

fn split(ops: &[Op], target: usize) -> Vec<Range<usize>> {
    let mut ranges = Vec::new();
    let mut start = 0;
    for i in 1..ops.len() {
        let size = i - start;
        if size < target {
            continue;
        }
        // Preserve adjacent chains and siblings within a bounded overrun.
        let prev = ops[i - 1];
        let inputs = ops[i].operands();
        if size < target + target / 2 && (inputs.contains(&prev.dst()) || inputs == prev.operands())
        {
            continue;
        }
        ranges.push(start..i);
        start = i;
    }
    if start < ops.len() {
        ranges.push(start..ops.len());
    }
    ranges
}

// Literal masks occur both as Const and as extracted subwords. The
// implicit zero slot and all unproven constants stay conservative.
fn bitwise_masks(ops: &[Op], slots: usize) -> Vec<(u64, u64)> {
    let mut constants = vec![None::<u64>; slots];
    let mut masks = vec![(u64::MAX, u64::MAX); ops.len()];
    for (i, &op) in ops.iter().enumerate() {
        let Some(dst) = op.dst() else { continue };
        constants[dst] = match op {
            Op::Const(_, v) => Some(v),
            Op::Copy(_, s) => constants[s],
            Op::Bits {
                source,
                shift,
                mask,
                merge: false,
                ..
            } => {
                constants[source].map(|v| (if shift < 0 { v >> -shift } else { v << shift }) & mask)
            }
            Op::Binary { a, b, op, mask, .. } => {
                let used = |c: Option<u64>| match (op, c) {
                    (B::BitAnd, Some(c)) => c,
                    (B::BitOr, Some(c)) => !c,
                    _ => u64::MAX,
                };
                if constants[a].is_none() || constants[b].is_none() {
                    masks[i] = (used(constants[b]), used(constants[a]));
                }
                match (constants[a], constants[b], op) {
                    (Some(x), Some(y), B::BitAnd) => Some((x & y) & mask),
                    (Some(x), Some(y), B::BitOr) => Some((x | y) & mask),
                    (Some(x), Some(y), B::BitXor) => Some((x ^ y) & mask),
                    _ => None,
                }
            }
            _ => None,
        };
    }
    masks
}

// Keep the full traced operation sequence. The second sweep only tightens
// wakeup masks. A dead input can be evaluated with zero in the native body.
fn propagate(op: Op, need: u64, bits: bool, masks: (u64, u64), local: &mut BTreeMap<usize, u64>) {
    let mut mark = |s, mask| {
        *local.entry(s).or_default() |= if mask == 0 || bits { mask } else { u64::MAX };
    };
    if !bits {
        for s in op.operands().into_iter().flatten() {
            mark(s, need);
        }
        return;
    }
    match op {
        Op::Copy(_, s) => mark(s, need),
        Op::Bits {
            dst,
            source,
            shift,
            mask,
            merge,
        } => {
            let part = need & mask;
            mark(
                source,
                if shift < 0 {
                    part << -shift
                } else {
                    part >> shift
                },
            );
            if merge {
                mark(dst, need & !mask);
            }
        }
        Op::Mux { cond, a, b, .. } => {
            mark(cond, u64::MAX);
            mark(a, need);
            mark(b, need);
        }
        Op::Binary { op, a, b, mask, .. } => {
            let result = need & mask;
            let used = match op {
                B::BitAnd | B::BitOr | B::BitXor => result,
                // A carry or borrow can reach any more significant bit.
                B::Add | B::Sub | B::Mul => {
                    u64::MAX.checked_shr(result.leading_zeros()).unwrap_or(0)
                }
                _ => u64::MAX,
            };
            mark(a, used & masks.0);
            mark(b, used & masks.1);
        }
        Op::Lookup { a, b, table, .. } => {
            mark(a, table.input_mask & ((1 << table.a_bits) - 1));
            mark(b, table.input_mask >> table.a_bits);
        }
        _ => {
            for s in op.operands().into_iter().flatten() {
                mark(s, u64::MAX);
            }
        }
    }
}

pub(super) fn build(comb: &[Op], published: &[u64], config: Config) -> Result<Plan, RuntimeError> {
    let mut live = published.to_vec();
    let ops = liveness::trace(comb.iter(), &mut live);
    live.copy_from_slice(published);
    let mut slots = live.len();
    let masks = config.bits.then(|| bitwise_masks(&ops, slots));
    let mut final_word = BTreeSet::new();
    let mut groups = Vec::new();
    let mut inputs = Vec::new();
    for range in split(&ops, config.target).into_iter().rev() {
        let mut local = BTreeMap::new();
        let mut stores = BTreeMap::new();
        let mut seen = BTreeSet::new();
        let mut mandatory = range.len() < config.always_below;
        for index in range.clone().rev() {
            let op = ops[index];
            let dst = op
                .dst()
                .ok_or_else(|| invalid("side effect in sparse settle"))?;
            mandatory |= matches!(op, Op::Gather { .. });
            let mut need = local.remove(&dst).unwrap_or(0);
            if seen.insert(dst) {
                let out = std::mem::take(&mut live[dst]);
                if out != 0 {
                    // Only the final visible definition may overwrite the
                    // published slot. Earlier versions survive skipped groups.
                    let storage = if published[dst] != 0 && final_word.insert(dst) {
                        dst
                    } else {
                        slots += 1;
                        slots - 1
                    };
                    stores.insert(
                        dst,
                        Boundary {
                            storage,
                            live: out,
                            ..Default::default()
                        },
                    );
                    need |= out;
                }
            }
            let mask = masks.as_ref().map_or((!0, !0), |m| m[index]);
            propagate(op, need, config.bits, mask, &mut local);
        }
        for (&slot, &mask) in &local {
            live[slot] |= mask;
        }
        inputs.push(local);
        groups.push(Group {
            range,
            mandatory,
            stores,
            loads: Vec::new(),
        });
    }
    groups.reverse();
    let mut roots = BTreeMap::new();
    let mut writer = vec![None::<usize>; live.len()];
    for (i, local) in inputs.into_iter().rev().enumerate() {
        let mandatory = groups[i].mandatory;
        for (slot, mask) in local {
            if mask == 0 {
                continue;
            }
            let boundary = match writer[slot] {
                Some(j) => groups[j].stores.get_mut(&slot).unwrap(),
                None => roots.entry(slot).or_insert_with(|| {
                    slots += 1;
                    Boundary {
                        storage: slots - 1,
                        ..Default::default()
                    }
                }),
            };
            if !mandatory {
                *boundary.users.entry((i / 64, mask)).or_default() |= 1 << (i % 64);
            }
            let storage = if writer[slot].is_none() {
                slot
            } else {
                boundary.storage
            };
            groups[i].loads.push((slot, storage));
        }
        for &dst in groups[i].stores.keys() {
            writer[dst] = Some(i);
        }
    }
    let dirty = slots;
    let ready = dirty + groups.len().div_ceil(64);
    if ready >= i32::MAX as usize / 8 {
        return Err(invalid("sparse cache exceeds native displacement"));
    }
    Ok(Plan {
        ops,
        groups,
        roots,
        dirty,
        ready,
    })
}
