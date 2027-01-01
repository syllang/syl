//! Rising-edge (`syl_edge`) specialization:
//! 1) Automatic reset-zero fast-path (`if (__builtin_expect(p[rst] == 0, 1))`)
//!    with a `noinline, cold` `syl_edge_cold` fallback for `rst != 0`.
//! 2) Sound `[BitOrigin; 64]` bit-exact self-hold enable gating for scalar
//!    state registers, grouping registers sharing the same guard and sinking
//!    guard-exclusive pure SSA cones and safe live-in loads inside each guard.
//! 3) Dead-cone sinking into `Op::Scatter` enable guards.
use super::super::FastOp as Op;
use super::emit;
use crate::HwBinaryOp as B;
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write,
};

#[cfg(test)]
#[path = "edge_opt_test.rs"]
mod tests;

const MIN_RST_OUTPUTS: usize = 8;
const MAX_GUARD_TERMS: usize = 3;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum BitOrigin {
    Zero,
    One,
    Old(u8),
    Unknown,
}

#[derive(Clone, Copy)]
struct LookupTable {
    a_bits: u32,
    input_mask: u64,
    stride: u32,
    values: u64,
    output_mask: u64,
}

#[derive(Clone, Copy)]
enum SsaOp {
    Const(u64),
    Copy(usize),
    Bits {
        dst_old: usize,
        source: usize,
        shift: i32,
        mask: u64,
        merge: bool,
    },
    Binary {
        a: usize,
        b: usize,
        op: B,
        mask: u64,
    },
    SignedBinary {
        a: usize,
        b: usize,
        op: B,
        width: u32,
    },
    MulHigh {
        a: usize,
        b: usize,
    },
    Mux {
        cond: usize,
        a: usize,
        b: usize,
    },
    Lookup {
        a: usize,
        b: usize,
        table: LookupTable,
    },
    Scatter {
        base: usize,
        depth: usize,
        address: usize,
        data: usize,
        enable: usize,
    },
    Check {
        cond: usize,
        id: usize,
    },
    Stop,
}

impl SsaOp {
    fn pure_operands(self) -> [usize; 3] {
        match self {
            Self::Const(_) | Self::Stop | Self::Scatter { .. } | Self::Check { .. } => [0, 0, 0],
            Self::Copy(s) => [s, 0, 0],
            Self::Bits {
                dst_old,
                source,
                merge,
                ..
            } => [source, if merge { dst_old } else { 0 }, 0],
            Self::Binary { a, b, .. }
            | Self::SignedBinary { a, b, .. }
            | Self::MulHigh { a, b }
            | Self::Lookup { a, b, .. } => [a, b, 0],
            Self::Mux { cond, a, b } => [cond, a, b],
        }
    }

    fn is_pure(self) -> bool {
        !matches!(self, Self::Scatter { .. } | Self::Check { .. } | Self::Stop)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
struct GuardTerm {
    id: usize,
    active_high: bool,
}

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Debug)]
struct Guard(Vec<GuardTerm>);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Place {
    Unconditional,
    Guard(usize),
    Scatter(usize),
}

fn merge_place(cur: Option<Place>, next: Place) -> Option<Place> {
    match cur {
        None => Some(next),
        Some(p) if p == next => Some(p),
        Some(_) => Some(Place::Unconditional),
    }
}

fn hi_mask(max_val: u64) -> u64 {
    if max_val == 0 {
        0
    } else {
        u64::MAX >> max_val.leading_zeros()
    }
}

fn extend_i64(x: u64, width: u32) -> i64 {
    let n = 64 - width;
    ((x << n) as i64) >> n
}

fn eval_const_binary(op: B, x: u64, y: u64, mask: u64) -> u64 {
    let raw = match op {
        B::Add => x.wrapping_add(y),
        B::Sub => x.wrapping_sub(y),
        B::Mul => x.wrapping_mul(y),
        B::BitAnd => x & y,
        B::BitOr => x | y,
        B::BitXor => x ^ y,
        B::AndAnd => u64::from(x != 0 && y != 0),
        B::OrOr => u64::from(x != 0 || y != 0),
        B::Lt => u64::from(x < y),
        B::LtEq => u64::from(x <= y),
        B::Gt => u64::from(x > y),
        B::GtEq => u64::from(x >= y),
        B::Eq => u64::from(x == y),
        B::NotEq => u64::from(x != y),
        B::Div => {
            if y == 0 {
                0
            } else {
                x / y
            }
        }
        B::Rem => {
            if y == 0 {
                0
            } else {
                x % y
            }
        }
        B::Shl => {
            if y < 64 {
                x << y
            } else {
                0
            }
        }
        B::Shr => {
            if y < 64 {
                x >> y
            } else {
                0
            }
        }
        _ => unreachable!("validated FastOp binary"),
    };
    raw & mask
}

fn eval_const_signed(op: B, x: u64, y: u64, width: u32) -> u64 {
    let sx = extend_i64(x, width);
    let sy = extend_i64(y, width);
    let width_mask = u64::MAX >> (64 - width);
    let raw = match op {
        B::Div => {
            if sy == 0 {
                0
            } else if sx == i64::MIN && sy == -1 {
                sx as u64
            } else {
                (sx / sy) as u64
            }
        }
        B::Rem => {
            if sy == 0 || (sx == i64::MIN && sy == -1) {
                0
            } else {
                (sx % sy) as u64
            }
        }
        B::AShr => (sx >> y.min(63)) as u64,
        B::Lt => u64::from(sx < sy),
        B::LtEq => u64::from(sx <= sy),
        B::Gt => u64::from(sx > sy),
        B::GtEq => u64::from(sx >= sy),
        _ => unreachable!("validated FastOp signed binary"),
    };
    raw & width_mask
}

fn const_bits(val: u64) -> [BitOrigin; 64] {
    std::array::from_fn(|k| {
        if (val >> k) & 1 != 0 {
            BitOrigin::One
        } else {
            BitOrigin::Zero
        }
    })
}

fn is_all_zero(bits: &[BitOrigin; 64]) -> bool {
    bits.iter().all(|&b| b == BitOrigin::Zero)
}

fn is_nonzero(bits: &[BitOrigin; 64]) -> bool {
    bits.iter().any(|&b| b == BitOrigin::One)
}

fn as_const(bits: &[BitOrigin; 64]) -> Option<u64> {
    let mut val = 0u64;
    for (k, &b) in bits.iter().enumerate() {
        match b {
            BitOrigin::Zero => {}
            BitOrigin::One => val |= 1u64 << k,
            BitOrigin::Old(_) | BitOrigin::Unknown => return None,
        }
    }
    Some(val)
}

fn mask_bits(bits: &mut [BitOrigin; 64], mask: u64) {
    for (k, b) in bits.iter_mut().enumerate() {
        if (mask >> k) & 1 == 0 {
            *b = BitOrigin::Zero;
        }
    }
}

fn unknown_masked(mask: u64) -> [BitOrigin; 64] {
    std::array::from_fn(|k| {
        if (mask >> k) & 1 != 0 {
            BitOrigin::Unknown
        } else {
            BitOrigin::Zero
        }
    })
}

fn eval_op_bits(op: SsaOp, vals: &[[BitOrigin; 64]]) -> [BitOrigin; 64] {
    match op {
        SsaOp::Const(n) => const_bits(n),
        SsaOp::Copy(s) => vals[s],
        SsaOp::Bits {
            dst_old,
            source,
            shift,
            mask,
            merge,
        } => {
            let s = vals[source];
            let mut out = if merge {
                vals[dst_old]
            } else {
                [BitOrigin::Zero; 64]
            };
            for (k, slot) in out.iter_mut().enumerate() {
                if (mask >> k) & 1 != 0 {
                    let src_bit = k as i32 - shift;
                    *slot = if (0..64).contains(&src_bit) {
                        s[src_bit as usize]
                    } else {
                        BitOrigin::Zero
                    };
                }
            }
            out
        }
        SsaOp::Mux { cond, a, b } => {
            if is_all_zero(&vals[cond]) {
                vals[b]
            } else if is_nonzero(&vals[cond]) {
                vals[a]
            } else {
                std::array::from_fn(|k| {
                    if vals[a][k] == vals[b][k] {
                        vals[a][k]
                    } else {
                        BitOrigin::Unknown
                    }
                })
            }
        }
        SsaOp::Binary { a, b, op, mask } => {
            let va = &vals[a];
            let vb = &vals[b];
            if let (Some(ca), Some(cb)) = (as_const(va), as_const(vb)) {
                return const_bits(eval_const_binary(op, ca, cb, mask));
            }
            match op {
                B::BitAnd => {
                    let mut out = std::array::from_fn(|k| match (va[k], vb[k]) {
                        (BitOrigin::Zero, _) | (_, BitOrigin::Zero) => BitOrigin::Zero,
                        (BitOrigin::One, x) | (x, BitOrigin::One) => x,
                        (x, y) if x == y => x,
                        _ => BitOrigin::Unknown,
                    });
                    mask_bits(&mut out, mask);
                    out
                }
                B::BitOr => {
                    let mut out = std::array::from_fn(|k| match (va[k], vb[k]) {
                        (BitOrigin::One, _) | (_, BitOrigin::One) => BitOrigin::One,
                        (BitOrigin::Zero, x) | (x, BitOrigin::Zero) => x,
                        (x, y) if x == y => x,
                        _ => BitOrigin::Unknown,
                    });
                    mask_bits(&mut out, mask);
                    out
                }
                B::BitXor => {
                    let mut out = std::array::from_fn(|k| match (va[k], vb[k]) {
                        (BitOrigin::Zero, x) | (x, BitOrigin::Zero) => x,
                        (BitOrigin::One, BitOrigin::One) => BitOrigin::Zero,
                        (x, y) if x == y && x != BitOrigin::Unknown => BitOrigin::Zero,
                        _ => BitOrigin::Unknown,
                    });
                    mask_bits(&mut out, mask);
                    out
                }
                B::AndAnd => {
                    if is_all_zero(va) || is_all_zero(vb) {
                        const_bits(0)
                    } else if is_nonzero(va) && is_nonzero(vb) {
                        const_bits(1 & mask)
                    } else {
                        unknown_masked(1 & mask)
                    }
                }
                B::OrOr => {
                    if is_nonzero(va) || is_nonzero(vb) {
                        const_bits(1 & mask)
                    } else if is_all_zero(va) && is_all_zero(vb) {
                        const_bits(0)
                    } else {
                        unknown_masked(1 & mask)
                    }
                }
                B::Eq | B::NotEq => {
                    let definitely_ne = (0..64).any(|k| {
                        matches!(
                            (va[k], vb[k]),
                            (BitOrigin::Zero, BitOrigin::One) | (BitOrigin::One, BitOrigin::Zero)
                        )
                    });
                    let definitely_eq =
                        (0..64).all(|k| va[k] == vb[k] && va[k] != BitOrigin::Unknown);
                    if definitely_ne {
                        const_bits(u64::from(op == B::NotEq) & mask)
                    } else if definitely_eq {
                        const_bits(u64::from(op == B::Eq) & mask)
                    } else {
                        unknown_masked(1 & mask)
                    }
                }
                B::Add => {
                    if is_all_zero(vb) {
                        let mut out = *va;
                        mask_bits(&mut out, mask);
                        out
                    } else if is_all_zero(va) {
                        let mut out = *vb;
                        mask_bits(&mut out, mask);
                        out
                    } else {
                        unknown_masked(mask)
                    }
                }
                B::Sub => {
                    if is_all_zero(vb) {
                        let mut out = *va;
                        mask_bits(&mut out, mask);
                        out
                    } else {
                        unknown_masked(mask)
                    }
                }
                B::Lt | B::LtEq | B::Gt | B::GtEq => unknown_masked(1 & mask),
                _ => unknown_masked(mask),
            }
        }
        SsaOp::SignedBinary { a, b, op, width } => {
            if let (Some(ca), Some(cb)) = (as_const(&vals[a]), as_const(&vals[b])) {
                return const_bits(eval_const_signed(op, ca, cb, width));
            }
            let mask = if matches!(op, B::Lt | B::LtEq | B::Gt | B::GtEq) {
                1
            } else {
                u64::MAX >> (64 - width)
            };
            unknown_masked(mask)
        }
        SsaOp::MulHigh { a, b } => {
            if let (Some(ca), Some(cb)) = (as_const(&vals[a]), as_const(&vals[b])) {
                const_bits(((u128::from(ca) * u128::from(cb)) >> 64) as u64)
            } else {
                [BitOrigin::Unknown; 64]
            }
        }
        SsaOp::Lookup { a, b, table } => {
            if let (Some(ca), Some(cb)) = (as_const(&vals[a]), as_const(&vals[b])) {
                let key = ((ca & ((1u64 << table.a_bits) - 1)) | (cb << table.a_bits))
                    & table.input_mask;
                const_bits((table.values >> (key << table.stride)) & table.output_mask)
            } else {
                unknown_masked(table.output_mask)
            }
        }
        SsaOp::Scatter { .. } | SsaOp::Check { .. } | SsaOp::Stop => [BitOrigin::Zero; 64],
    }
}

fn build_ssa(
    ops: &[Op],
    inputs: &[u64],
    slot_masks: &[u64],
) -> (Vec<SsaOp>, Vec<usize>, Vec<u64>) {
    let n_slots = inputs.len();
    let first = n_slots + 1;
    let mut ver = vec![0usize; n_slots];
    let mut known_mask = vec![0u64; first + ops.len()];
    for (slot, &live) in inputs.iter().enumerate() {
        if live != 0 {
            ver[slot] = slot + 1;
            known_mask[slot + 1] = slot_masks.get(slot).copied().unwrap_or(u64::MAX);
        }
    }
    let mut ssa = Vec::with_capacity(ops.len());
    for (i, &op) in ops.iter().enumerate() {
        let id = first + i;
        let (sop, out_mask) = match op {
            Op::Const(_, n) => (SsaOp::Const(n), n),
            Op::Copy(_, s) => (SsaOp::Copy(ver[s]), known_mask[ver[s]]),
            Op::Bits {
                dst,
                source,
                shift,
                mask,
                merge,
            } => {
                let s_mask = known_mask[ver[source]];
                let n = shift.unsigned_abs();
                let shifted = if shift >= 0 { s_mask << n } else { s_mask >> n };
                let mut res = shifted & mask;
                if merge {
                    res |= known_mask[ver[dst]] & !mask;
                }
                (
                    SsaOp::Bits {
                        dst_old: ver[dst],
                        source: ver[source],
                        shift,
                        mask,
                        merge,
                    },
                    res,
                )
            }
            Op::Binary { a, b, op, mask, .. } => {
                let ma = known_mask[ver[a]];
                let mb = known_mask[ver[b]];
                let res = match op {
                    B::BitAnd => ma & mb & mask,
                    B::BitOr | B::BitXor => (ma | mb) & mask,
                    B::Eq | B::NotEq | B::Lt | B::LtEq | B::Gt | B::GtEq | B::AndAnd | B::OrOr => {
                        1 & mask
                    }
                    B::Shr | B::Div => hi_mask(ma) & mask,
                    B::Rem => hi_mask(ma.min(mb)) & mask,
                    B::Add => ma.checked_add(mb).map_or(u64::MAX, hi_mask) & mask,
                    _ => mask,
                };
                (
                    SsaOp::Binary {
                        a: ver[a],
                        b: ver[b],
                        op,
                        mask,
                    },
                    res,
                )
            }
            Op::SignedBinary {
                a, b, op, width, ..
            } => {
                let width_mask = u64::MAX >> (64 - width);
                let res = if matches!(op, B::Lt | B::LtEq | B::Gt | B::GtEq) {
                    1
                } else {
                    width_mask
                };
                (
                    SsaOp::SignedBinary {
                        a: ver[a],
                        b: ver[b],
                        op,
                        width,
                    },
                    res,
                )
            }
            Op::MulHigh { a, b, .. } => (
                SsaOp::MulHigh {
                    a: ver[a],
                    b: ver[b],
                },
                u64::MAX,
            ),
            Op::Mux { cond, a, b, .. } => (
                SsaOp::Mux {
                    cond: ver[cond],
                    a: ver[a],
                    b: ver[b],
                },
                known_mask[ver[a]] | known_mask[ver[b]],
            ),
            Op::Lookup { a, b, table, .. } => (
                SsaOp::Lookup {
                    a: ver[a],
                    b: ver[b],
                    table: LookupTable {
                        a_bits: table.a_bits,
                        input_mask: table.input_mask,
                        stride: table.stride,
                        values: table.values,
                        output_mask: table.output_mask,
                    },
                },
                table.output_mask,
            ),
            Op::Scatter {
                base,
                depth,
                address,
                data,
                enable,
            } => (
                SsaOp::Scatter {
                    base,
                    depth,
                    address: ver[address],
                    data: ver[data],
                    enable: ver[enable],
                },
                0,
            ),
            Op::Check(s, cid) => (SsaOp::Check { cond: ver[s], id: cid }, 0),
            Op::Stop => (SsaOp::Stop, 0),
            Op::Gather { .. } => unreachable!("Gather filtered before build_ssa"),
        };
        ssa.push(sop);
        if let Some(dst) = op.dst() {
            known_mask[id] = out_mask;
            ver[dst] = id;
        }
    }
    (ssa, ver, known_mask)
}

fn deref_copy(ssa: &[SsaOp], first: usize, mut id: usize) -> usize {
    while let Some(i) = id.checked_sub(first) {
        if let SsaOp::Copy(src) = ssa[i] {
            id = src;
        } else {
            break;
        }
    }
    id
}

fn detect_rst_slot(
    ssa: &[SsaOp],
    first: usize,
    final_ver: &[usize],
    outputs: &[u64],
    inputs: &[u64],
    slot_masks: &[u64],
) -> Option<usize> {
    let mut votes: BTreeMap<usize, usize> = BTreeMap::new();
    for (slot, &mask) in outputs.iter().enumerate() {
        if mask == 0 || final_ver[slot] < first {
            continue;
        }
        let mut root = deref_copy(ssa, first, final_ver[slot]);
        if let Some(i) = root.checked_sub(first)
            && let SsaOp::Bits {
                source,
                shift: 0,
                merge: false,
                ..
            } = ssa[i]
        {
            root = deref_copy(ssa, first, source);
        }
        if let Some(i) = root.checked_sub(first)
            && let SsaOp::Mux { cond, .. } = ssa[i]
        {
            let c = deref_copy(ssa, first, cond);
            if c != 0 && c < first {
                let rst_slot = c - 1;
                if inputs[rst_slot] != 0
                    && slot_masks.get(rst_slot).is_none_or(|&m| m == 1)
                {
                    *votes.entry(rst_slot).or_default() += 1;
                }
            }
        }
    }
    votes
        .into_iter()
        .max_by_key(|&(_, count)| count)
        .filter(|&(_, count)| count >= MIN_RST_OUTPUTS)
        .map(|(slot, _)| slot)
}

fn specialize_ssa(
    ssa: &[SsaOp],
    first: usize,
    final_ver: &[usize],
    known_mask_in: &[u64],
    rst_slot: Option<usize>,
) -> (Vec<SsaOp>, Vec<usize>, Vec<usize>, Vec<Option<u64>>, Vec<u64>) {
    let total = first + ssa.len();
    let mut alias: Vec<usize> = (0..total).collect();
    let mut const_val: Vec<Option<u64>> = vec![None; total];
    let mut known_mask = known_mask_in.to_vec();
    const_val[0] = Some(0);
    if let Some(rst) = rst_slot {
        let rst_id = rst + 1;
        alias[rst_id] = 0;
        const_val[rst_id] = Some(0);
        known_mask[rst_id] = 0;
    }

    let mut out_ssa = Vec::with_capacity(ssa.len());
    for (i, &op) in ssa.iter().enumerate() {
        let id = first + i;
        let map = |x: usize, alias: &[usize], cv: &[Option<u64>]| -> usize {
            let a = alias[x];
            if cv[a] == Some(0) { 0 } else { a }
        };
        let simplified = match op {
            SsaOp::Const(n) => {
                const_val[id] = Some(n);
                known_mask[id] = n;
                if n == 0 {
                    alias[id] = 0;
                }
                SsaOp::Const(n)
            }
            SsaOp::Copy(s) => {
                let s = map(s, &alias, &const_val);
                alias[id] = s;
                const_val[id] = const_val[s];
                known_mask[id] = known_mask[s];
                SsaOp::Copy(s)
            }
            SsaOp::Bits {
                dst_old,
                source,
                shift,
                mask,
                merge,
            } => {
                let s = map(source, &alias, &const_val);
                let d = if merge {
                    map(dst_old, &alias, &const_val)
                } else {
                    0
                };
                if !merge
                    && let Some(cs) = const_val[s]
                {
                    let n = shift.unsigned_abs();
                    let shifted = if shift >= 0 { cs << n } else { cs >> n };
                    let val = shifted & mask;
                    const_val[id] = Some(val);
                    known_mask[id] = val;
                    if val == 0 {
                        alias[id] = 0;
                    }
                    SsaOp::Const(val)
                } else if merge
                    && let (Some(cs), Some(cd)) = (const_val[s], const_val[d])
                {
                    let n = shift.unsigned_abs();
                    let shifted = if shift >= 0 { cs << n } else { cs >> n };
                    let val = (shifted & mask) | (cd & !mask);
                    const_val[id] = Some(val);
                    known_mask[id] = val;
                    if val == 0 {
                        alias[id] = 0;
                    }
                    SsaOp::Const(val)
                } else if !merge && shift == 0 && (known_mask[s] & !mask) == 0 {
                    alias[id] = s;
                    const_val[id] = const_val[s];
                    known_mask[id] = known_mask[s];
                    SsaOp::Copy(s)
                } else {
                    let s_mask = known_mask[s];
                    let n = shift.unsigned_abs();
                    let shifted = if shift >= 0 { s_mask << n } else { s_mask >> n };
                    known_mask[id] = (shifted & mask) | if merge { known_mask[d] & !mask } else { 0 };
                    SsaOp::Bits {
                        dst_old: d,
                        source: s,
                        shift,
                        mask,
                        merge,
                    }
                }
            }
            SsaOp::Mux { cond, a, b } => {
                let c = map(cond, &alias, &const_val);
                let a = map(a, &alias, &const_val);
                let b = map(b, &alias, &const_val);
                if const_val[c] == Some(0) {
                    alias[id] = b;
                    const_val[id] = const_val[b];
                    known_mask[id] = known_mask[b];
                    SsaOp::Copy(b)
                } else if const_val[c].is_some_and(|v| v != 0) || a == b {
                    alias[id] = a;
                    const_val[id] = const_val[a];
                    known_mask[id] = known_mask[a];
                    SsaOp::Copy(a)
                } else {
                    known_mask[id] = known_mask[a] | known_mask[b];
                    SsaOp::Mux { cond: c, a, b }
                }
            }
            SsaOp::Binary { a, b, op: bop, mask } => {
                let a = map(a, &alias, &const_val);
                let b = map(b, &alias, &const_val);
                if let (Some(ca), Some(cb)) = (const_val[a], const_val[b]) {
                    let val = eval_const_binary(bop, ca, cb, mask);
                    const_val[id] = Some(val);
                    known_mask[id] = val;
                    if val == 0 {
                        alias[id] = 0;
                    }
                    SsaOp::Const(val)
                } else if matches!(bop, B::BitAnd | B::AndAnd)
                    && (const_val[a] == Some(0) || const_val[b] == Some(0))
                {
                    const_val[id] = Some(0);
                    known_mask[id] = 0;
                    alias[id] = 0;
                    SsaOp::Const(0)
                } else if bop == B::OrOr
                    && (const_val[a].is_some_and(|v| v != 0)
                        || const_val[b].is_some_and(|v| v != 0))
                {
                    let val = 1 & mask;
                    const_val[id] = Some(val);
                    known_mask[id] = val;
                    if val == 0 {
                        alias[id] = 0;
                    }
                    SsaOp::Const(val)
                } else if bop == B::OrOr && const_val[b] == Some(0) && known_mask[a] <= 1 && (mask & 1) == 1 {
                    alias[id] = a;
                    const_val[id] = const_val[a];
                    known_mask[id] = known_mask[a];
                    SsaOp::Copy(a)
                } else if bop == B::OrOr && const_val[a] == Some(0) && known_mask[b] <= 1 && (mask & 1) == 1 {
                    alias[id] = b;
                    const_val[id] = const_val[b];
                    known_mask[id] = known_mask[b];
                    SsaOp::Copy(b)
                } else if matches!(bop, B::BitOr | B::BitXor)
                    && const_val[b] == Some(0)
                    && (known_mask[a] & !mask) == 0
                {
                    alias[id] = a;
                    const_val[id] = const_val[a];
                    known_mask[id] = known_mask[a];
                    SsaOp::Copy(a)
                } else if matches!(bop, B::BitOr | B::BitXor)
                    && const_val[a] == Some(0)
                    && (known_mask[b] & !mask) == 0
                {
                    alias[id] = b;
                    const_val[id] = const_val[b];
                    known_mask[id] = known_mask[b];
                    SsaOp::Copy(b)
                } else {
                    let ma = known_mask[a];
                    let mb = known_mask[b];
                    known_mask[id] = match bop {
                        B::BitAnd => ma & mb & mask,
                        B::BitOr | B::BitXor => (ma | mb) & mask,
                        B::Eq
                        | B::NotEq
                        | B::Lt
                        | B::LtEq
                        | B::Gt
                        | B::GtEq
                        | B::AndAnd
                        | B::OrOr => 1 & mask,
                        B::Shr | B::Div => hi_mask(ma) & mask,
                        B::Rem => hi_mask(ma.min(mb)) & mask,
                        B::Add => ma.checked_add(mb).map_or(u64::MAX, hi_mask) & mask,
                        _ => mask,
                    };
                    SsaOp::Binary { a, b, op: bop, mask }
                }
            }
            SsaOp::SignedBinary {
                a,
                b,
                op: bop,
                width,
            } => {
                let a = map(a, &alias, &const_val);
                let b = map(b, &alias, &const_val);
                if let (Some(ca), Some(cb)) = (const_val[a], const_val[b]) {
                    let val = eval_const_signed(bop, ca, cb, width);
                    const_val[id] = Some(val);
                    known_mask[id] = val;
                    if val == 0 {
                        alias[id] = 0;
                    }
                    SsaOp::Const(val)
                } else {
                    SsaOp::SignedBinary {
                        a,
                        b,
                        op: bop,
                        width,
                    }
                }
            }
            SsaOp::MulHigh { a, b } => {
                let a = map(a, &alias, &const_val);
                let b = map(b, &alias, &const_val);
                if let (Some(ca), Some(cb)) = (const_val[a], const_val[b]) {
                    let val = ((u128::from(ca) * u128::from(cb)) >> 64) as u64;
                    const_val[id] = Some(val);
                    known_mask[id] = val;
                    if val == 0 {
                        alias[id] = 0;
                    }
                    SsaOp::Const(val)
                } else {
                    SsaOp::MulHigh { a, b }
                }
            }
            SsaOp::Lookup { a, b, table } => {
                let a = map(a, &alias, &const_val);
                let b = map(b, &alias, &const_val);
                SsaOp::Lookup { a, b, table }
            }
            SsaOp::Scatter {
                base,
                depth,
                address,
                data,
                enable,
            } => SsaOp::Scatter {
                base,
                depth,
                address: map(address, &alias, &const_val),
                data: map(data, &alias, &const_val),
                enable: map(enable, &alias, &const_val),
            },
            SsaOp::Check { cond, id: cid } => SsaOp::Check {
                cond: map(cond, &alias, &const_val),
                id: cid,
            },
            SsaOp::Stop => SsaOp::Stop,
        };
        out_ssa.push(simplified);
    }

    let new_final: Vec<usize> = final_ver
        .iter()
        .map(|&v| {
            let a = alias[v];
            if const_val[a] == Some(0) { 0 } else { a }
        })
        .collect();
    (out_ssa, new_final, alias, const_val, known_mask)
}

fn collect_cone(ssa: &[SsaOp], first: usize, root: usize) -> Vec<usize> {
    let mut visited = BTreeSet::new();
    let mut stack = Vec::new();
    if root >= first {
        stack.push(root - first);
    }
    while let Some(i) = stack.pop() {
        if !visited.insert(i) {
            continue;
        }
        for arg in ssa[i].pure_operands() {
            if let Some(j) = arg.checked_sub(first)
                && !visited.contains(&j)
            {
                stack.push(j);
            }
        }
    }
    visited.into_iter().collect()
}

fn prove_self_hold(
    ssa: &[SsaOp],
    first: usize,
    cone: &[usize],
    root: usize,
    slot: usize,
    slot_mask: u64,
    known_mask: &[u64],
    guard: &Guard,
) -> bool {
    let total = first + ssa.len();
    let mut vals = vec![[BitOrigin::Zero; 64]; total];
    for id in 1..first {
        if id == slot + 1 {
            vals[id] = std::array::from_fn(|k| {
                if (slot_mask >> k) & 1 != 0 {
                    BitOrigin::Old(k as u8)
                } else {
                    BitOrigin::Zero
                }
            });
        } else {
            vals[id] = unknown_masked(known_mask[id]);
        }
    }

    let mut overrides: Vec<(usize, [BitOrigin; 64])> = Vec::with_capacity(guard.0.len());
    for term in &guard.0 {
        if term.id == 0 {
            return false;
        }
        let inactive = if term.active_high {
            [BitOrigin::Zero; 64]
        } else {
            // Active-low inactive means v{id} != 0; only bit-exact as 1 when 1-bit.
            if known_mask[term.id] > 1 {
                return false;
            }
            const_bits(1)
        };
        if term.id < first {
            if term.id == slot + 1 {
                return false;
            }
            vals[term.id] = inactive;
        } else {
            overrides.push((term.id, inactive));
        }
    }

    for &i in cone {
        let id = first + i;
        if let Some(&(_, ov)) = overrides.iter().find(|&&(oid, _)| oid == id) {
            vals[id] = ov;
        } else {
            vals[id] = eval_op_bits(ssa[i], &vals);
        }
    }

    let result = vals[root];
    (0..64).all(|k| {
        if (slot_mask >> k) & 1 != 0 {
            result[k] == BitOrigin::Old(k as u8)
        } else {
            result[k] == BitOrigin::Zero
        }
    })
}

fn expand_guard_term(
    ssa: &[SsaOp],
    first: usize,
    known_mask: &[u64],
    const_val: &[Option<u64>],
    id: usize,
    depth: usize,
    out: &mut Vec<GuardTerm>,
) {
    if id == 0 || const_val[id].is_some() {
        return;
    }
    let term_hi = GuardTerm {
        id,
        active_high: true,
    };
    if !out.contains(&term_hi) {
        out.push(term_hi);
    }
    if known_mask[id] <= 1 {
        let term_lo = GuardTerm {
            id,
            active_high: false,
        };
        if !out.contains(&term_lo) {
            out.push(term_lo);
        }
    }
    if depth == 0 {
        return;
    }
    if let Some(i) = id.checked_sub(first) {
        match ssa[i] {
            // Unwrap logical negation: (x == 0) or (x ^ 1) for 1-bit x.
            SsaOp::Binary {
                a,
                b,
                op: B::Eq,
                ..
            } => {
                if const_val[b] == Some(0) && a != 0 {
                    expand_guard_term(ssa, first, known_mask, const_val, a, depth - 1, out);
                } else if const_val[a] == Some(0) && b != 0 {
                    expand_guard_term(ssa, first, known_mask, const_val, b, depth - 1, out);
                }
            }
            SsaOp::Binary {
                a,
                b,
                op: B::BitXor,
                ..
            } => {
                if const_val[b] == Some(1) && known_mask[a] <= 1 {
                    expand_guard_term(ssa, first, known_mask, const_val, a, depth - 1, out);
                } else if const_val[a] == Some(1) && known_mask[b] <= 1 {
                    expand_guard_term(ssa, first, known_mask, const_val, b, depth - 1, out);
                }
            }
            // Decompose BitAnd / AndAnd only when at least one side is derived
            // (e.g. `csr_we & (csr_addr == 0x300)`), keeping `live_in & live_in`
            // tight unless the caller needs a shared factor.
            SsaOp::Binary {
                a,
                b,
                op: B::BitAnd | B::AndAnd,
                ..
            } if a >= first || b >= first => {
                expand_guard_term(ssa, first, known_mask, const_val, a, depth - 1, out);
                expand_guard_term(ssa, first, known_mask, const_val, b, depth - 1, out);
            }
            _ => {}
        }
    }
}

fn collect_spine_terms(
    ssa: &[SsaOp],
    first: usize,
    known_mask: &[u64],
    const_val: &[Option<u64>],
    root: usize,
) -> Vec<GuardTerm> {
    let mut mux_conds = Vec::new();
    let mut stack = vec![(root, 4usize)];
    let mut seen = BTreeSet::new();
    while let Some((id, rem)) = stack.pop() {
        if id < first || !seen.insert(id) {
            continue;
        }
        match ssa[id - first] {
            SsaOp::Copy(s) => stack.push((s, rem)),
            SsaOp::Bits {
                source,
                dst_old,
                merge,
                ..
            } => {
                stack.push((source, rem));
                if merge {
                    stack.push((dst_old, rem));
                }
            }
            SsaOp::Mux { cond, a, b } => {
                if !mux_conds.contains(&cond) {
                    mux_conds.push(cond);
                }
                if rem > 0 {
                    stack.push((a, rem - 1));
                    stack.push((b, rem - 1));
                }
            }
            SsaOp::Binary {
                a,
                b,
                op: B::BitOr | B::BitAnd | B::BitXor,
                ..
            } if rem > 0 => {
                stack.push((a, rem - 1));
                stack.push((b, rem - 1));
            }
            _ => {}
        }
    }

    let mut terms = Vec::new();
    for cond in mux_conds {
        expand_guard_term(ssa, first, known_mask, const_val, cond, 3, &mut terms);
    }
    terms
}

fn find_best_guard(
    ssa: &[SsaOp],
    first: usize,
    ssa_depth: &[usize],
    known_mask: &[u64],
    const_val: &[Option<u64>],
    slot: usize,
    root: usize,
    slot_mask: u64,
) -> Option<Guard> {
    let cone = collect_cone(ssa, first, root);
    let mut terms = collect_spine_terms(ssa, first, known_mask, const_val, root);
    if terms.is_empty() {
        return None;
    }
    // Prefer shallower, active-high terms first.
    terms.sort_by_key(|t| (!t.active_high, ssa_depth[t.id], t.id));
    terms.dedup();

    let rank = |g: &Guard| -> (usize, usize, usize, Vec<GuardTerm>) {
        let negs = g.0.iter().filter(|t| !t.active_high).count();
        let depth_sum: usize = g.0.iter().map(|t| ssa_depth[t.id]).sum();
        (g.0.len(), negs, depth_sum, g.0.clone())
    };

    // 1) Try 1-term guards first.
    let mut best: Option<Guard> = None;
    for &t in &terms {
        let cand = Guard(vec![t]);
        if prove_self_hold(ssa, first, &cone, root, slot, slot_mask, known_mask, &cand)
            && best.as_ref().is_none_or(|b| rank(&cand) < rank(b))
        {
            best = Some(cand);
        }
    }
    if best.is_some() {
        return best;
    }

    // 2) Try 2-term guards (using top 10 terms).
    let limit2 = terms.len().min(10);
    for i in 0..limit2 {
        for j in (i + 1)..limit2 {
            if terms[i].id == terms[j].id {
                continue;
            }
            let mut v = vec![terms[i], terms[j]];
            v.sort();
            let cand = Guard(v);
            if prove_self_hold(ssa, first, &cone, root, slot, slot_mask, known_mask, &cand)
                && best.as_ref().is_none_or(|b| rank(&cand) < rank(b))
            {
                best = Some(cand);
            }
        }
    }
    if best.is_some() || MAX_GUARD_TERMS < 3 {
        return best;
    }

    // 3) Try 3-term guards (using top 7 terms).
    let limit3 = terms.len().min(7);
    for i in 0..limit3 {
        for j in (i + 1)..limit3 {
            if terms[i].id == terms[j].id {
                continue;
            }
            for k in (j + 1)..limit3 {
                if terms[k].id == terms[i].id || terms[k].id == terms[j].id {
                    continue;
                }
                let mut v = vec![terms[i], terms[j], terms[k]];
                v.sort();
                let cand = Guard(v);
                if prove_self_hold(ssa, first, &cone, root, slot, slot_mask, known_mask, &cand)
                    && best.as_ref().is_none_or(|b| rank(&cand) < rank(b))
                {
                    best = Some(cand);
                }
            }
        }
    }
    best
}

fn format_val_with(
    id: usize,
    first: usize,
    const_val: &[Option<u64>],
    is_readonly: &[bool],
    forwarded: Option<&[Option<String>]>,
    prefix: &str,
) -> String {
    if id == 0 {
        format!("{prefix}0")
    } else if let Some(c) = const_val[id] {
        format!("{c}ULL")
    } else if id < first {
        if let Some(Some(expr)) = forwarded.and_then(|f| f.get(id - 1)) {
            expr.clone()
        } else if is_readonly[id - 1] {
            format!("p[{}]", id - 1)
        } else {
            format!("{prefix}{id}")
        }
    } else {
        format!("{prefix}{id}")
    }
}

fn format_ssa_rhs_with(
    op: SsaOp,
    first: usize,
    const_val: &[Option<u64>],
    is_readonly: &[bool],
    forwarded: Option<&[Option<String>]>,
    prefix: &str,
) -> String {
    let v = |id: usize| format_val_with(id, first, const_val, is_readonly, forwarded, prefix);
    match op {
        SsaOp::Const(n) => format!("{n}ULL"),
        SsaOp::Copy(s) => v(s),
        SsaOp::Bits {
            dst_old,
            source,
            shift,
            mask,
            merge,
        } => {
            let token = if shift < 0 { ">>" } else { "<<" };
            let n = shift.unsigned_abs();
            let mut bits = format!("(({} {token} {n}) & {mask}ULL)", v(source));
            if merge {
                write!(bits, " | ({} & {}ULL)", v(dst_old), !mask).unwrap();
            }
            bits
        }
        SsaOp::Binary { a, b, op: bop, mask } => {
            format!("({}) & {mask}ULL", emit::binary_expr(bop, &v(a), &v(b), false))
        }
        SsaOp::SignedBinary {
            a,
            b,
            op: bop,
            width,
        } => {
            let n = 64 - width;
            let extend = |id| format!("extend({},{n})", v(id));
            let y = if bop == B::AShr { v(b) } else { extend(b) };
            let width_mask = u64::MAX >> n;
            format!(
                "(U)({}) & {width_mask}ULL",
                emit::binary_expr(bop, &extend(a), &y, true)
            )
        }
        SsaOp::MulHigh { a, b } => format!("((__uint128_t){} * {}) >> 64", v(a), v(b)),
        SsaOp::Mux { cond, a, b } => format!("{} ? {} : {}", v(cond), v(a), v(b)),
        SsaOp::Lookup { a, b, table } => {
            let bits = table.a_bits;
            let key = format!(
                "((({} & {}ULL) | ({} << {bits})) & {}ULL)",
                v(a),
                (1u64 << bits) - 1,
                v(b),
                table.input_mask
            );
            format!(
                "({}ULL >> ({key} << {})) & {}ULL",
                table.values, table.stride, table.output_mask
            )
        }
        SsaOp::Scatter { .. } | SsaOp::Check { .. } | SsaOp::Stop => unreachable!(),
    }
}

fn format_guard_expr_with(
    guard: &Guard,
    first: usize,
    const_val: &[Option<u64>],
    is_readonly: &[bool],
    forwarded: Option<&[Option<String>]>,
    prefix: &str,
) -> String {
    if guard.0.iter().all(|t| t.active_high) {
        guard
            .0
            .iter()
            .map(|t| format_val_with(t.id, first, const_val, is_readonly, forwarded, prefix))
            .collect::<Vec<_>>()
            .join(" | ")
    } else {
        guard
            .0
            .iter()
            .map(|t| {
                let expr = format_val_with(t.id, first, const_val, is_readonly, forwarded, prefix);
                if t.active_high {
                    expr
                } else {
                    format!("!{expr}")
                }
            })
            .collect::<Vec<_>>()
            .join(" || ")
    }
}

/// Attempt to emit an optimized `syl_edge` (reset-zero fast-path + sound
/// `[BitOrigin; 64]` self-hold enable gating + `Scatter` cone sinking).
/// Returns `true` if emitted, or `false` to fall back to the generic emitter.
pub(super) fn try_emit(
    c: &mut String,
    attrs: &str,
    ops: &[Op],
    inputs: &[u64],
    outputs: &[u64],
    slot_masks: &[u64],
) -> bool {
    emit_edge_core(c, attrs, ops, inputs, outputs, slot_masks, None, None)
}

/// Emit the inlined non-reset rising-edge body inside `syl_run_core`, directly
/// substituting `forwarded[slot]` SSA values from the low phase and specializing
/// `known_rst_slot == 0`. Uses `e`-prefixed SSA variables (`e0`, `e{id}`).
pub(super) fn emit_batch_edge(
    c: &mut String,
    ops: &[Op],
    inputs: &[u64],
    outputs: &[u64],
    slot_masks: &[u64],
    known_rst_slot: usize,
    forwarded: &[Option<String>],
) -> bool {
    emit_edge_core(
        c,
        "",
        ops,
        inputs,
        outputs,
        slot_masks,
        Some(known_rst_slot),
        Some(forwarded),
    )
}

#[allow(clippy::too_many_arguments)]
fn emit_edge_core(
    c: &mut String,
    attrs: &str,
    ops: &[Op],
    inputs: &[u64],
    outputs: &[u64],
    slot_masks: &[u64],
    known_rst_slot: Option<usize>,
    forwarded: Option<&[Option<String>]>,
) -> bool {
    let inlined = forwarded.is_some();
    let prefix = if inlined { "e" } else { "v" };
    if ops.is_empty() {
        if inlined {
            c.push_str("U f=UINT64_MAX;\n");
            return true;
        }
        return false;
    }
    if ops.iter().any(|op| matches!(op, Op::Gather { .. })) {
        return false;
    }
    let mut ram_ranges = Vec::new();
    for &op in ops {
        if let Op::Scatter { base, depth, .. } = op
            && depth > 0
        {
            ram_ranges.push((base, base + depth));
        }
    }
    for (slot, &mask) in outputs.iter().enumerate() {
        if mask != 0 && ram_ranges.iter().any(|&(lo, hi)| slot >= lo && slot < hi) {
            return false;
        }
    }

    let n_slots = inputs.len();
    let first = n_slots + 1;
    let (raw_ssa, raw_final, raw_known_mask) = build_ssa(ops, inputs, slot_masks);
    let rst_slot = if inlined {
        known_rst_slot
    } else {
        detect_rst_slot(&raw_ssa, first, &raw_final, outputs, inputs, slot_masks)
    };
    let (ssa, final_ver, alias, const_val, known_mask) =
        specialize_ssa(&raw_ssa, first, &raw_final, &raw_known_mask, rst_slot);

    let mut ssa_depth = vec![0usize; first + ssa.len()];
    for (i, &op) in ssa.iter().enumerate() {
        let id = first + i;
        if alias[id] != id || const_val[id].is_some() {
            ssa_depth[id] = ssa_depth[alias[id]];
            continue;
        }
        let mut d = 0;
        for arg in op.pure_operands() {
            if arg != 0 {
                d = d.max(ssa_depth[arg] + 1);
            }
        }
        ssa_depth[id] = d;
    }

    // Identify self-hold guarded outputs and identity-nop outputs.
    let mut unguarded_outputs: Vec<(usize, usize)> = Vec::new();
    let mut guarded_map: BTreeMap<Guard, Vec<(usize, usize)>> = BTreeMap::new();
    let mut skipped_identity = 0usize;
    for (slot, &mask) in outputs.iter().enumerate() {
        if mask == 0 || raw_final[slot] < first {
            continue;
        }
        let f_id = final_ver[slot];
        if f_id == slot + 1 && inputs[slot] != 0 {
            skipped_identity += 1;
            continue;
        }
        if f_id >= first && const_val[f_id].is_none() && inputs[slot] != 0 {
            let slot_mask = slot_masks.get(slot).copied().unwrap_or(u64::MAX);
            if let Some(guard) = find_best_guard(
                &ssa,
                first,
                &ssa_depth,
                &known_mask,
                &const_val,
                slot,
                f_id,
                slot_mask,
            ) {
                guarded_map.entry(guard).or_default().push((slot, f_id));
                continue;
            }
        }
        unguarded_outputs.push((slot, f_id));
    }

    let guard_groups: Vec<(Guard, Vec<(usize, usize)>)> = guarded_map.into_iter().collect();
    let gated_regs: usize = guard_groups.iter().map(|(_, regs)| regs.len()).sum();

    // Collect Scatters and Checks in original order.
    let mut scatters: Vec<(usize, usize, usize, usize, usize)> = Vec::new();
    let mut checks: Vec<(usize, usize)> = Vec::new();
    for &op in &ssa {
        match op {
            SsaOp::Scatter {
                base,
                depth,
                address,
                data,
                enable,
            } => {
                if const_val[enable] != Some(0) {
                    scatters.push((base, depth, address, data, enable));
                }
            }
            SsaOp::Check { cond, id } => {
                if !const_val[cond].is_some_and(|v| v != 0) {
                    checks.push((cond, id));
                }
            }
            _ => {}
        }
    }

    // Place every live SSA op and live-in load into the narrowest safe region.
    let mut op_place: Vec<Option<Place>> = vec![None; ssa.len()];
    let mut live_in_place: Vec<Option<Place>> = vec![None; n_slots];
    let mark_use = |id: usize, place: Place, op_p: &mut [Option<Place>], in_p: &mut [Option<Place>]| {
        if id == 0 || const_val[id].is_some() {
            return;
        }
        if let Some(i) = id.checked_sub(first) {
            op_p[i] = merge_place(op_p[i], place);
        } else {
            in_p[id - 1] = merge_place(in_p[id - 1], place);
        }
    };

    for &(cond, _) in &checks {
        mark_use(cond, Place::Unconditional, &mut op_place, &mut live_in_place);
    }
    for (sc_idx, &(_, _, address, data, enable)) in scatters.iter().enumerate() {
        mark_use(enable, Place::Unconditional, &mut op_place, &mut live_in_place);
        mark_use(address, Place::Scatter(sc_idx), &mut op_place, &mut live_in_place);
        mark_use(data, Place::Scatter(sc_idx), &mut op_place, &mut live_in_place);
    }
    for &(_, f_id) in &unguarded_outputs {
        mark_use(f_id, Place::Unconditional, &mut op_place, &mut live_in_place);
    }
    for (g_idx, (guard, regs)) in guard_groups.iter().enumerate() {
        for term in &guard.0 {
            mark_use(term.id, Place::Unconditional, &mut op_place, &mut live_in_place);
        }
        for &(_, f_id) in regs {
            mark_use(f_id, Place::Guard(g_idx), &mut op_place, &mut live_in_place);
        }
    }

    for i in (0..ssa.len()).rev() {
        let Some(place) = op_place[i] else {
            continue;
        };
        if !ssa[i].is_pure() || alias[first + i] != first + i || const_val[first + i].is_some() {
            op_place[i] = None;
            continue;
        }
        for arg in ssa[i].pure_operands() {
            mark_use(arg, place, &mut op_place, &mut live_in_place);
        }
    }

    // Check if any optimization actually fires when emitting standalone syl_edge.
    let any_sunk_scatter = op_place
        .iter()
        .any(|&p| matches!(p, Some(Place::Scatter(_))));
    if !inlined
        && rst_slot.is_none()
        && guard_groups.is_empty()
        && skipped_identity == 0
        && !any_sunk_scatter
    {
        return false;
    }

    // Protect live-in reads from write-after-read hazards when sinking loads.
    let mut written_uncond = vec![false; n_slots];
    for &(slot, _) in &unguarded_outputs {
        written_uncond[slot] = true;
    }
    let mut written_by_guard = vec![None::<usize>; n_slots];
    for (g_idx, (_, regs)) in guard_groups.iter().enumerate() {
        for &(slot, _) in regs {
            written_by_guard[slot] = Some(g_idx);
        }
    }
    let in_ram = |slot: usize| ram_ranges.iter().any(|&(lo, hi)| slot >= lo && slot < hi);
    if let Some(fwd) = forwarded {
        for (slot, expr) in fwd.iter().enumerate() {
            if expr.is_some()
                && (in_ram(slot) || written_uncond[slot] || written_by_guard[slot].is_some())
            {
                return false;
            }
        }
    }
    let is_readonly: Vec<bool> = (0..n_slots)
        .map(|slot| !in_ram(slot) && !written_uncond[slot] && written_by_guard[slot].is_none())
        .collect();
    for (slot, place) in live_in_place.iter_mut().enumerate() {
        if is_readonly[slot] {
            *place = None;
            continue;
        }
        match *place {
            Some(Place::Guard(g_idx)) => {
                if in_ram(slot)
                    || written_uncond[slot]
                    || written_by_guard[slot].is_some_and(|w| w != g_idx)
                {
                    *place = Some(Place::Unconditional);
                }
            }
            Some(Place::Scatter(_)) => {
                if in_ram(slot) {
                    *place = Some(Place::Unconditional);
                }
            }
            _ => {}
        }
    }

    if !inlined {
        // Emit cold reset fallback helper when reset fast-path is active.
        if rst_slot.is_some() {
            emit::phase_helper(c, "syl_edge_cold", ops, inputs, outputs, slot_masks);
        }

        writeln!(c, "{attrs} U syl_edge(U * __restrict p) {{").unwrap();
        if let Some(rst) = rst_slot {
            writeln!(
                c,
                "if (__builtin_expect(p[{rst}] != 0, 0)) return syl_edge_cold(p);"
            )
            .unwrap();
        }
    }
    writeln!(c, "U f=UINT64_MAX;\nconst U {prefix}0=0;").unwrap();

    // 1) Unconditional live-in loads (only mutable slots needing pre-write snapshots).
    for (slot, &place) in live_in_place.iter().enumerate() {
        if place == Some(Place::Unconditional) {
            writeln!(c, "const U {prefix}{}=p[{slot}];", slot + 1).unwrap();
        }
    }
    // 2) Unconditional pure SSA definitions.
    for (i, &place) in op_place.iter().enumerate() {
        if place == Some(Place::Unconditional) {
            let rhs =
                format_ssa_rhs_with(ssa[i], first, &const_val, &is_readonly, forwarded, prefix);
            writeln!(c, "const U {prefix}{}={rhs};", first + i).unwrap();
        }
    }
    // 3) Assertions (Checks).
    for &(cond, cid) in &checks {
        let cv = if cond == 0 {
            "0ULL".to_owned()
        } else {
            format_val_with(cond, first, &const_val, &is_readonly, forwarded, prefix)
        };
        writeln!(c, "if (!{cv} && f>{cid}ULL) f={cid}ULL;").unwrap();
    }
    // 4) Scatters with sunk dead-cones.
    for (sc_idx, &(base, depth, address, data, enable)) in scatters.iter().enumerate() {
        let en = format_val_with(enable, first, &const_val, &is_readonly, forwarded, prefix);
        let addr = format_val_with(address, first, &const_val, &is_readonly, forwarded, prefix);
        let dat = format_val_with(data, first, &const_val, &is_readonly, forwarded, prefix);
        let in_bounds = depth > 0 && known_mask[address] < depth as u64;
        let has_sunk = live_in_place.contains(&Some(Place::Scatter(sc_idx)))
            || op_place.contains(&Some(Place::Scatter(sc_idx)));
        if !has_sunk {
            if in_bounds {
                writeln!(c, "if ({en}) p[{base}+{addr}]={dat};").unwrap();
            } else {
                writeln!(c, "if ({en} && {addr}<{depth}) p[{base}+{addr}]={dat};").unwrap();
            }
        } else {
            writeln!(c, "if ({en}) {{").unwrap();
            for (slot, &place) in live_in_place.iter().enumerate() {
                if place == Some(Place::Scatter(sc_idx)) {
                    writeln!(c, "const U {prefix}{}=p[{slot}];", slot + 1).unwrap();
                }
            }
            for (i, &place) in op_place.iter().enumerate() {
                if place == Some(Place::Scatter(sc_idx)) {
                    let rhs = format_ssa_rhs_with(
                        ssa[i],
                        first,
                        &const_val,
                        &is_readonly,
                        forwarded,
                        prefix,
                    );
                    writeln!(c, "const U {prefix}{}={rhs};", first + i).unwrap();
                }
            }
            if in_bounds {
                writeln!(c, "p[{base}+{addr}]={dat};").unwrap();
            } else {
                writeln!(c, "if ({addr}<{depth}) p[{base}+{addr}]={dat};").unwrap();
            }
            c.push_str("}\n");
        }
    }
    // 5) Unguarded scalar register stores.
    for &(slot, f_id) in &unguarded_outputs {
        let rhs = format_val_with(f_id, first, &const_val, &is_readonly, forwarded, prefix);
        writeln!(c, "p[{slot}]={rhs};").unwrap();
    }
    // 6) Guarded self-hold register groups.
    for (g_idx, (guard, regs)) in guard_groups.iter().enumerate() {
        let cond = format_guard_expr_with(guard, first, &const_val, &is_readonly, forwarded, prefix);
        writeln!(c, "if ({cond}) {{").unwrap();
        for (slot, &place) in live_in_place.iter().enumerate() {
            if place == Some(Place::Guard(g_idx)) {
                writeln!(c, "const U {prefix}{}=p[{slot}];", slot + 1).unwrap();
            }
        }
        for (i, &place) in op_place.iter().enumerate() {
            if place == Some(Place::Guard(g_idx)) {
                let rhs = format_ssa_rhs_with(
                    ssa[i],
                    first,
                    &const_val,
                    &is_readonly,
                    forwarded,
                    prefix,
                );
                writeln!(c, "const U {prefix}{}={rhs};", first + i).unwrap();
            }
        }
        for &(slot, f_id) in regs {
            let rhs = format_val_with(f_id, first, &const_val, &is_readonly, forwarded, prefix);
            writeln!(c, "p[{slot}]={rhs};").unwrap();
        }
        c.push_str("}\n");
    }

    if !inlined {
        c.push_str("return f;\n}\n");
        writeln!(
            c,
            "/* aot-edge rst={} gated-regs={gated_regs} guard-groups={} skipped-id={skipped_identity} */",
            rst_slot.map_or(-1i64, |s| s as i64),
            guard_groups.len(),
        )
        .unwrap();
        #[cfg(feature = "aot-cone")]
        writeln!(c, "/* aot-cone phase=syl_edge guards=0 */").unwrap();
    }
    true
}
