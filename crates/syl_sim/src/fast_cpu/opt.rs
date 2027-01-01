//! Sound word-level DFG optimizations for whole-design `FastProgram` schedules:
//! 1. Known-bits & constant propagation with algebraic simplifications.
//! 2. Unwritten all-zero memory pruning (fixed-point with pass 1).
//! 3. Clobber-safe SSA copy propagation & value-numbering CSE.
//! 4. Dead temporary store elimination.
use super::kernel::{FastOp as Op, execute_scalar};
use super::mask;
use crate::HwBinaryOp as B;
use std::collections::{HashMap, HashSet};
use std::mem::Discriminant;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Known {
    zero: u64,
    one: u64,
}

impl Known {
    const UNKNOWN: Self = Self { zero: 0, one: 0 };
    const ZERO: Self = Self {
        zero: u64::MAX,
        one: 0,
    };

    #[inline]
    fn constant(v: u64) -> Self {
        Self { zero: !v, one: v }
    }

    #[inline]
    fn masked(valid_mask: u64) -> Self {
        Self {
            zero: !valid_mask,
            one: 0,
        }
    }

    #[inline]
    fn is_const(self) -> Option<u64> {
        ((self.zero | self.one) == u64::MAX).then_some(self.one)
    }

    #[inline]
    fn is_zero(self) -> bool {
        self.zero == u64::MAX
    }

    #[inline]
    fn is_nonzero(self) -> bool {
        self.one != 0
    }

    #[inline]
    fn fits_mask(self, m: u64) -> bool {
        (self.zero | m) == u64::MAX
    }
}

#[inline]
fn hi_zero_for_max(max_val: u64) -> u64 {
    if max_val == 0 {
        u64::MAX
    } else {
        !(u64::MAX >> max_val.leading_zeros())
    }
}

fn eval_const_op(op: Op, va: u64, vb: u64) -> u64 {
    let mut scratch = [va, vb, 0];
    let probe = match op {
        Op::Binary { op, mask, .. } => Op::Binary {
            dst: 2,
            a: 0,
            b: 1,
            op,
            mask,
        },
        Op::SignedBinary { op, width, .. } => Op::SignedBinary {
            dst: 2,
            a: 0,
            b: 1,
            op,
            width,
        },
        _ => unreachable!("eval_const_op expects Binary or SignedBinary"),
    };
    execute_scalar(&[probe], &mut scratch, false);
    scratch[2]
}

fn simplify_bits(
    dst: usize,
    source: usize,
    shift: i32,
    bit_mask: u64,
    mut merge: bool,
    known: &[Known],
) -> (Op, Known) {
    if merge && known[dst].fits_mask(bit_mask) {
        merge = false;
    }
    let ks = known[source];
    let (s_zero, s_one) = if shift >= 0 {
        let s = shift as u32;
        let low_zeros = if s == 0 { 0 } else { (1u64 << s) - 1 };
        ((ks.zero << s) | low_zeros, ks.one << s)
    } else {
        let s = (-shift) as u32;
        let high_zeros = if s == 0 { 0 } else { u64::MAX << (64 - s) };
        ((ks.zero >> s) | high_zeros, ks.one >> s)
    };
    let ext_zero = s_zero | !bit_mask;
    let ext_one = s_one & bit_mask;
    let res = if merge {
        let kd = known[dst];
        Known {
            zero: (ext_zero & bit_mask) | (kd.zero & !bit_mask),
            one: (ext_one & bit_mask) | (kd.one & !bit_mask),
        }
    } else {
        Known {
            zero: ext_zero,
            one: ext_one,
        }
    };
    let op = if let Some(c) = res.is_const() {
        Op::Const(dst, c)
    } else if !merge && shift == 0 && ks.fits_mask(bit_mask) {
        Op::Copy(dst, source)
    } else {
        Op::Bits {
            dst,
            source,
            shift,
            mask: bit_mask,
            merge,
        }
    };
    (op, res)
}

fn simplify_binary(
    dst: usize,
    a: usize,
    b: usize,
    op: B,
    bit_mask: u64,
    known: &[Known],
) -> (Op, Known) {
    let ka = known[a];
    let kb = known[b];
    if let (Some(va), Some(vb)) = (ka.is_const(), kb.is_const()) {
        let val = eval_const_op(
            Op::Binary {
                dst,
                a,
                b,
                op,
                mask: bit_mask,
            },
            va,
            vb,
        );
        return (Op::Const(dst, val), Known::constant(val));
    }
    if bit_mask == 0 {
        return (Op::Const(dst, 0), Known::ZERO);
    }
    // Algebraic identities.
    match op {
        B::Add | B::BitOr | B::BitXor => {
            if kb.is_zero() {
                return simplify_bits(dst, a, 0, bit_mask, false, known);
            }
            if ka.is_zero() {
                return simplify_bits(dst, b, 0, bit_mask, false, known);
            }
            if a == b {
                if op == B::BitXor {
                    return (Op::Const(dst, 0), Known::ZERO);
                }
                if op == B::BitOr {
                    return simplify_bits(dst, a, 0, bit_mask, false, known);
                }
            }
        }
        B::Sub => {
            if kb.is_zero() {
                return simplify_bits(dst, a, 0, bit_mask, false, known);
            }
            if a == b {
                return (Op::Const(dst, 0), Known::ZERO);
            }
        }
        B::Shl => {
            if ka.is_zero() {
                return (Op::Const(dst, 0), Known::ZERO);
            }
            if let Some(c) = kb.is_const() {
                if c >= 64 {
                    return (Op::Const(dst, 0), Known::ZERO);
                }
                return simplify_bits(dst, a, c as i32, bit_mask, false, known);
            }
        }
        B::Shr => {
            if ka.is_zero() {
                return (Op::Const(dst, 0), Known::ZERO);
            }
            if let Some(c) = kb.is_const() {
                if c >= 64 {
                    return (Op::Const(dst, 0), Known::ZERO);
                }
                let s = c as u32;
                let high_zeros = if s == 0 { 0 } else { u64::MAX << (64 - s) };
                let shifted_zero = (ka.zero >> s) | high_zeros;
                if (shifted_zero | bit_mask) == u64::MAX {
                    return simplify_bits(dst, a, -(c as i32), bit_mask, false, known);
                }
            }
        }
        B::BitAnd => {
            if let Some(c) = kb.is_const() {
                let m = bit_mask & c;
                if m == 0 {
                    return (Op::Const(dst, 0), Known::ZERO);
                }
                return simplify_bits(dst, a, 0, m, false, known);
            }
            if let Some(c) = ka.is_const() {
                let m = bit_mask & c;
                if m == 0 {
                    return (Op::Const(dst, 0), Known::ZERO);
                }
                return simplify_bits(dst, b, 0, m, false, known);
            }
            if a == b {
                return simplify_bits(dst, a, 0, bit_mask, false, known);
            }
        }
        B::Mul => {
            if ka.is_zero() || kb.is_zero() {
                return (Op::Const(dst, 0), Known::ZERO);
            }
            if kb.is_const() == Some(1) {
                return simplify_bits(dst, a, 0, bit_mask, false, known);
            }
            if ka.is_const() == Some(1) {
                return simplify_bits(dst, b, 0, bit_mask, false, known);
            }
        }
        B::Div => {
            if ka.is_zero() || kb.is_zero() {
                return (Op::Const(dst, 0), Known::ZERO);
            }
            if kb.is_const() == Some(1) && ka.fits_mask(bit_mask) {
                return simplify_bits(dst, a, 0, bit_mask, false, known);
            }
        }
        B::Rem => {
            if ka.is_zero() || kb.is_zero() || kb.is_const() == Some(1) {
                return (Op::Const(dst, 0), Known::ZERO);
            }
        }
        B::AndAnd => {
            if ka.is_zero() || kb.is_zero() {
                return (Op::Const(dst, 0), Known::ZERO);
            }
            if ka.is_nonzero() && kb.is_nonzero() {
                let v = 1 & bit_mask;
                return (Op::Const(dst, v), Known::constant(v));
            }
            if (bit_mask & 1) == 1 {
                if ka.is_nonzero() && kb.fits_mask(1) {
                    return (Op::Copy(dst, b), kb);
                }
                if kb.is_nonzero() && ka.fits_mask(1) {
                    return (Op::Copy(dst, a), ka);
                }
            }
        }
        B::OrOr => {
            if ka.is_nonzero() || kb.is_nonzero() {
                let v = 1 & bit_mask;
                return (Op::Const(dst, v), Known::constant(v));
            }
            if ka.is_zero() && kb.is_zero() {
                return (Op::Const(dst, 0), Known::ZERO);
            }
            if (bit_mask & 1) == 1 {
                if ka.is_zero() && kb.fits_mask(1) {
                    return (Op::Copy(dst, b), kb);
                }
                if kb.is_zero() && ka.fits_mask(1) {
                    return (Op::Copy(dst, a), ka);
                }
            }
        }
        B::Eq => {
            if a == b {
                let v = 1 & bit_mask;
                return (Op::Const(dst, v), Known::constant(v));
            }
            if ((ka.zero & kb.one) | (ka.one & kb.zero)) != 0 {
                return (Op::Const(dst, 0), Known::ZERO);
            }
        }
        B::NotEq => {
            if a == b {
                return (Op::Const(dst, 0), Known::ZERO);
            }
            if ((ka.zero & kb.one) | (ka.one & kb.zero)) != 0 {
                let v = 1 & bit_mask;
                return (Op::Const(dst, v), Known::constant(v));
            }
        }
        B::Lt => {
            let (min_a, max_a) = (ka.one, !ka.zero);
            let (min_b, max_b) = (kb.one, !kb.zero);
            if max_a < min_b {
                let v = 1 & bit_mask;
                return (Op::Const(dst, v), Known::constant(v));
            }
            if min_a >= max_b {
                return (Op::Const(dst, 0), Known::ZERO);
            }
        }
        B::LtEq => {
            let (min_a, max_a) = (ka.one, !ka.zero);
            let (min_b, max_b) = (kb.one, !kb.zero);
            if max_a <= min_b {
                let v = 1 & bit_mask;
                return (Op::Const(dst, v), Known::constant(v));
            }
            if min_a > max_b {
                return (Op::Const(dst, 0), Known::ZERO);
            }
        }
        B::Gt => {
            let (min_a, max_a) = (ka.one, !ka.zero);
            let (min_b, max_b) = (kb.one, !kb.zero);
            if min_a > max_b {
                let v = 1 & bit_mask;
                return (Op::Const(dst, v), Known::constant(v));
            }
            if max_a <= min_b {
                return (Op::Const(dst, 0), Known::ZERO);
            }
        }
        B::GtEq => {
            let (min_a, max_a) = (ka.one, !ka.zero);
            let (min_b, max_b) = (kb.one, !kb.zero);
            if min_a >= max_b {
                let v = 1 & bit_mask;
                return (Op::Const(dst, v), Known::constant(v));
            }
            if max_a < min_b {
                return (Op::Const(dst, 0), Known::ZERO);
            }
        }
        _ => {}
    }

    let res = match op {
        B::BitAnd => Known {
            zero: ka.zero | kb.zero | !bit_mask,
            one: ka.one & kb.one & bit_mask,
        },
        B::BitOr => Known {
            zero: (ka.zero & kb.zero) | !bit_mask,
            one: (ka.one | kb.one) & bit_mask,
        },
        B::BitXor => Known {
            zero: ((ka.zero & kb.zero) | (ka.one & kb.one)) | !bit_mask,
            one: ((ka.zero & kb.one) | (ka.one & kb.zero)) & bit_mask,
        },
        B::Eq | B::NotEq | B::Lt | B::LtEq | B::Gt | B::GtEq | B::AndAnd | B::OrOr => {
            Known::masked(1 & bit_mask)
        }
        B::Add => {
            let hi_zero = match (!ka.zero).checked_add(!kb.zero) {
                Some(sum) => hi_zero_for_max(sum),
                None => 0,
            };
            Known {
                zero: hi_zero | !bit_mask,
                one: 0,
            }
        }
        B::Shr | B::Div => Known {
            zero: hi_zero_for_max(!ka.zero) | !bit_mask,
            one: 0,
        },
        B::Rem => Known {
            zero: hi_zero_for_max((!ka.zero).min(!kb.zero)) | !bit_mask,
            one: 0,
        },
        _ => Known::masked(bit_mask),
    };
    if let Some(c) = res.is_const() {
        return (Op::Const(dst, c), res);
    }
    (
        Op::Binary {
            dst,
            a,
            b,
            op,
            mask: bit_mask,
        },
        res,
    )
}

fn known_bits_pass(
    ops: &mut Vec<Op>,
    known: &mut [Known],
    mem_masks: &HashMap<usize, u64>,
) -> bool {
    let mut dropped_scatter = false;
    let mut out = Vec::with_capacity(ops.len());
    for &op in ops.iter() {
        match op {
            Op::Const(dst, v) => {
                known[dst] = Known::constant(v);
                out.push(op);
            }
            Op::Copy(dst, src) => {
                let k = known[src];
                known[dst] = k;
                if let Some(c) = k.is_const() {
                    out.push(Op::Const(dst, c));
                } else if dst != src {
                    out.push(op);
                }
            }
            Op::Bits {
                dst,
                source,
                shift,
                mask: bit_mask,
                merge,
            } => {
                let (new_op, res) = simplify_bits(dst, source, shift, bit_mask, merge, known);
                known[dst] = res;
                if !matches!(new_op, Op::Copy(d, s) if d == s) {
                    out.push(new_op);
                }
            }
            Op::Binary {
                dst,
                a,
                b,
                op: bop,
                mask: bit_mask,
            } => {
                let (new_op, res) = simplify_binary(dst, a, b, bop, bit_mask, known);
                known[dst] = res;
                if !matches!(new_op, Op::Copy(d, s) if d == s) {
                    out.push(new_op);
                }
            }
            Op::SignedBinary {
                dst,
                a,
                b,
                op: sop,
                width,
            } => {
                let ka = known[a];
                let kb = known[b];
                if let (Some(va), Some(vb)) = (ka.is_const(), kb.is_const()) {
                    let val = eval_const_op(op, va, vb);
                    known[dst] = Known::constant(val);
                    out.push(Op::Const(dst, val));
                } else {
                    known[dst] = if matches!(sop, B::Lt | B::LtEq | B::Gt | B::GtEq) {
                        Known::masked(1)
                    } else {
                        Known::masked(mask(width))
                    };
                    out.push(op);
                }
            }
            Op::MulHigh { dst, a, b } => {
                let ka = known[a];
                let kb = known[b];
                if let (Some(va), Some(vb)) = (ka.is_const(), kb.is_const()) {
                    let val = ((u128::from(va) * u128::from(vb)) >> 64) as u64;
                    known[dst] = Known::constant(val);
                    out.push(Op::Const(dst, val));
                } else if ka.is_zero() || kb.is_zero() {
                    known[dst] = Known::ZERO;
                    out.push(Op::Const(dst, 0));
                } else {
                    let max_hi = ((u128::from(!ka.zero) * u128::from(!kb.zero)) >> 64) as u64;
                    let res = Known {
                        zero: hi_zero_for_max(max_hi),
                        one: 0,
                    };
                    known[dst] = res;
                    if let Some(c) = res.is_const() {
                        out.push(Op::Const(dst, c));
                    } else {
                        out.push(op);
                    }
                }
            }
            Op::Lookup { dst, a, b, table } => {
                if let (Some(va), Some(vb)) = (known[a].is_const(), known[b].is_const()) {
                    let val = table.get(va, vb);
                    known[dst] = Known::constant(val);
                    out.push(Op::Const(dst, val));
                } else {
                    known[dst] = Known::masked(table.output_mask);
                    out.push(op);
                }
            }
            Op::Mux { dst, cond, a, b } => {
                let kc = known[cond];
                if kc.is_zero() {
                    let kb = known[b];
                    known[dst] = kb;
                    if let Some(c) = kb.is_const() {
                        out.push(Op::Const(dst, c));
                    } else if dst != b {
                        out.push(Op::Copy(dst, b));
                    }
                } else if kc.is_nonzero() {
                    let ka = known[a];
                    known[dst] = ka;
                    if let Some(c) = ka.is_const() {
                        out.push(Op::Const(dst, c));
                    } else if dst != a {
                        out.push(Op::Copy(dst, a));
                    }
                } else if a == b {
                    let ka = known[a];
                    known[dst] = ka;
                    if let Some(c) = ka.is_const() {
                        out.push(Op::Const(dst, c));
                    } else if dst != a {
                        out.push(Op::Copy(dst, a));
                    }
                } else {
                    let ka = known[a];
                    let kb = known[b];
                    let res = Known {
                        zero: ka.zero & kb.zero,
                        one: ka.one & kb.one,
                    };
                    known[dst] = res;
                    if let Some(c) = res.is_const() {
                        out.push(Op::Const(dst, c));
                    } else {
                        out.push(op);
                    }
                }
            }
            Op::Gather {
                dst,
                base,
                depth,
                address,
            } => {
                if depth == 0
                    || known[address]
                        .is_const()
                        .is_some_and(|addr| addr >= depth as u64)
                {
                    known[dst] = Known::ZERO;
                    out.push(Op::Const(dst, 0));
                } else {
                    let m = mem_masks.get(&base).copied().unwrap_or(u64::MAX);
                    known[dst] = Known::masked(m);
                    out.push(op);
                }
            }
            Op::Scatter {
                depth,
                address,
                enable,
                ..
            } => {
                if depth == 0
                    || known[enable].is_zero()
                    || known[address]
                        .is_const()
                        .is_some_and(|addr| addr >= depth as u64)
                {
                    dropped_scatter = true;
                } else {
                    out.push(op);
                }
            }
            Op::Check(..) | Op::Stop => out.push(op),
        }
    }
    *ops = out;
    dropped_scatter
}

#[derive(PartialEq, Eq, Hash)]
enum Expr {
    Const(u64),
    Bits(usize, i32, u64, Option<usize>),
    Binary(Discriminant<B>, usize, usize, u64),
    MulHigh(usize, usize),
    Signed(Discriminant<B>, usize, usize, u32),
    Mux(usize, usize, usize),
    Lookup(usize, usize, u32, u64, u32, u64, u64),
}

fn canonical_args(op: B, x: usize, y: usize) -> (usize, usize) {
    if x > y
        && matches!(
            op,
            B::Add
                | B::Mul
                | B::Eq
                | B::NotEq
                | B::BitAnd
                | B::BitOr
                | B::BitXor
                | B::AndAnd
                | B::OrOr
        )
    {
        (y, x)
    } else {
        (x, y)
    }
}

fn expr_key(op: Op, number: impl Fn(usize) -> usize) -> Option<Expr> {
    Some(match op {
        Op::Const(_, value) => Expr::Const(value),
        Op::Bits {
            dst,
            source,
            shift,
            mask,
            merge,
        } => Expr::Bits(number(source), shift, mask, merge.then(|| number(dst))),
        Op::Binary { a, b, op, mask, .. } => {
            let (x, y) = canonical_args(op, number(a), number(b));
            Expr::Binary(std::mem::discriminant(&op), x, y, mask)
        }
        Op::MulHigh { a, b, .. } => {
            let (x, y) = canonical_args(B::Mul, number(a), number(b));
            Expr::MulHigh(x, y)
        }
        Op::SignedBinary {
            a, b, op, width, ..
        } => {
            let (x, y) = canonical_args(op, number(a), number(b));
            Expr::Signed(std::mem::discriminant(&op), x, y, width)
        }
        Op::Mux { cond, a, b, .. } => Expr::Mux(number(cond), number(a), number(b)),
        Op::Lookup { a, b, table, .. } => Expr::Lookup(
            number(a),
            number(b),
            table.a_bits,
            table.input_mask,
            table.stride,
            table.values,
            table.output_mask,
        ),
        _ => return None,
    })
}

/// Clobber-safe copy propagation and value-numbering CSE.
/// Keeps `Op::Const` as an immediate (never extending another slot's live range)
/// and prefers fixed signal slots (`< fixed`) as representatives over temporaries.
fn dedup_and_copy_prop(ops: &mut Vec<Op>, fixed: usize, slots_count: usize) {
    let mut slot_vn: Vec<usize> = (0..slots_count).collect();
    let mut resident: HashMap<usize, usize> = HashMap::new();
    let mut expressions: HashMap<Expr, usize> = HashMap::new();
    let mut result = Vec::with_capacity(ops.len());

    let resolve = |s: usize, slot_vn: &[usize], resident: &HashMap<usize, usize>| -> usize {
        let vn = slot_vn[s];
        if let Some(&rep) = resident.get(&vn)
            && slot_vn[rep] == vn
        {
            return rep;
        }
        if vn < slots_count && slot_vn[vn] == vn {
            return vn;
        }
        s
    };

    for (i, &orig_op) in ops.iter().enumerate() {
        let op = match orig_op {
            Op::Const(..) | Op::Stop => orig_op,
            Op::Copy(d, s) => Op::Copy(d, resolve(s, &slot_vn, &resident)),
            Op::Bits {
                dst,
                source,
                shift,
                mask,
                merge,
            } => Op::Bits {
                dst,
                source: resolve(source, &slot_vn, &resident),
                shift,
                mask,
                merge,
            },
            Op::Binary {
                dst,
                a,
                b,
                op,
                mask,
            } => Op::Binary {
                dst,
                a: resolve(a, &slot_vn, &resident),
                b: resolve(b, &slot_vn, &resident),
                op,
                mask,
            },
            Op::MulHigh { dst, a, b } => Op::MulHigh {
                dst,
                a: resolve(a, &slot_vn, &resident),
                b: resolve(b, &slot_vn, &resident),
            },
            Op::SignedBinary {
                dst,
                a,
                b,
                op,
                width,
            } => Op::SignedBinary {
                dst,
                a: resolve(a, &slot_vn, &resident),
                b: resolve(b, &slot_vn, &resident),
                op,
                width,
            },
            Op::Mux { dst, cond, a, b } => Op::Mux {
                dst,
                cond: resolve(cond, &slot_vn, &resident),
                a: resolve(a, &slot_vn, &resident),
                b: resolve(b, &slot_vn, &resident),
            },
            Op::Lookup { dst, a, b, table } => Op::Lookup {
                dst,
                a: resolve(a, &slot_vn, &resident),
                b: resolve(b, &slot_vn, &resident),
                table,
            },
            Op::Gather {
                dst,
                base,
                depth,
                address,
            } => Op::Gather {
                dst,
                base,
                depth,
                address: resolve(address, &slot_vn, &resident),
            },
            Op::Scatter {
                base,
                depth,
                address,
                data,
                enable,
            } => Op::Scatter {
                base,
                depth,
                address: resolve(address, &slot_vn, &resident),
                data: resolve(data, &slot_vn, &resident),
                enable: resolve(enable, &slot_vn, &resident),
            },
            Op::Check(s, id) => Op::Check(resolve(s, &slot_vn, &resident), id),
        };

        let Some(dst) = op.dst() else {
            result.push(op);
            continue;
        };

        let fresh = slots_count + i;
        let value = match op {
            Op::Copy(_, s) => slot_vn[s],
            Op::Mux { a, b, .. } if slot_vn[a] == slot_vn[b] => slot_vn[a],
            Op::Bits {
                source,
                shift: 0,
                mask: u64::MAX,
                ..
            } => slot_vn[source],
            _ => match expr_key(op, |s| slot_vn[s]) {
                Some(key) => *expressions.entry(key).or_insert(fresh),
                None => fresh,
            },
        };

        // If dst already holds this exact value, this op is a redundant self-store.
        if slot_vn[dst] == value {
            continue;
        }

        let lowered = if matches!(op, Op::Const(..)) {
            op
        } else {
            let rep = resident
                .get(&value)
                .copied()
                .filter(|&s| slot_vn[s] == value)
                .or_else(|| (value < slots_count && slot_vn[value] == value).then_some(value));
            match rep {
                Some(s) if s == dst => continue,
                Some(s) => Op::Copy(dst, s),
                None => op,
            }
        };

        result.push(lowered);
        slot_vn[dst] = value;

        // Do not replace a live fixed-signal representative with a short-lived temporary,
        // and never bind constants to a representative slot (keep immediates free).
        if !matches!(op, Op::Const(..)) {
            let update = match resident.get(&value).copied() {
                None => true,
                Some(old) => slot_vn[old] != value || (old >= fixed && dst < fixed),
            };
            if update {
                resident.insert(value, dst);
            }
        }
    }
    *ops = result;
}

/// Eliminate dead writes to temporary slots (`>= fixed`) and overwritten dead writes
/// to fixed slots, while keeping every final value of fixed slots (`< fixed`) intact.
fn eliminate_dead_temps(ops: &mut Vec<Op>, fixed: usize, slots: usize) {
    let mut live = vec![0u64; slots];
    live[..fixed].fill(u64::MAX);
    let mut kept = Vec::with_capacity(ops.len());
    for &orig in ops.iter().rev() {
        let mut op = orig;
        let need = if let Some(dst) = op.dst() {
            let bits = std::mem::take(&mut live[dst]);
            if bits == 0 {
                continue;
            }
            bits
        } else {
            u64::MAX
        };
        match &mut op {
            Op::Copy(_, s) => live[*s] |= need,
            Op::Bits {
                dst,
                source,
                shift,
                mask,
                merge,
            } => {
                let copied = need & *mask;
                let retained = need & !*mask;
                if copied == 0 && *merge {
                    live[*dst] |= retained;
                    continue;
                }
                *merge &= retained != 0;
                if *merge {
                    live[*dst] |= retained;
                }
                if copied != 0 {
                    live[*source] |= if *shift >= 0 {
                        copied >> *shift
                    } else {
                        copied << -*shift
                    };
                }
            }
            Op::Stop => {}
            _ => {
                for slot in op.operands().into_iter().flatten() {
                    live[slot] = u64::MAX;
                }
            }
        }
        kept.push(op);
    }
    kept.reverse();
    *ops = kept;
}

pub(super) struct MemLimb {
    pub base: usize,
    pub valid_mask: u64,
    pub has_nonzero_init: bool,
}

pub(super) fn optimize(
    comb: &mut Vec<Op>,
    edge: &mut Vec<Op>,
    signals: &[(usize, u32)],
    mem_limbs: &[MemLimb],
    zero_slot: usize,
    fixed: usize,
    slots: usize,
) {
    let mut base_known = vec![Known::UNKNOWN; slots];
    base_known[zero_slot] = Known::ZERO;
    for &(base, width) in signals {
        if width > 0 {
            let rem = width % 64;
            if rem != 0 {
                let top = base + (width / 64) as usize;
                base_known[top] = Known::masked(mask(rem));
            }
        }
    }

    let mem_masks: HashMap<usize, u64> = mem_limbs
        .iter()
        .map(|limb| (limb.base, limb.valid_mask))
        .collect();

    // Fixed-point loop between known-bits propagation and unwritten-memory pruning.
    for _ in 0..4 {
        let mut known = base_known.clone();
        known_bits_pass(comb, &mut known, &mem_masks);
        // Temporary slots are never live across comb -> edge; fixed signal slots are.
        known[fixed..].fill(Known::UNKNOWN);
        known[zero_slot] = Known::ZERO;
        let dropped_scatter = known_bits_pass(edge, &mut known, &mem_masks);

        let mut written_bases: HashSet<usize> = HashSet::new();
        for op in edge.iter() {
            if let Op::Scatter { base, .. } = *op {
                written_bases.insert(base);
            }
        }
        let zero_limbs: HashSet<usize> = mem_limbs
            .iter()
            .filter(|limb| !limb.has_nonzero_init && !written_bases.contains(&limb.base))
            .map(|limb| limb.base)
            .collect();

        let mut pruned_gather = false;
        if !zero_limbs.is_empty() {
            for op in comb.iter_mut().chain(edge.iter_mut()) {
                if let Op::Gather { dst, base, .. } = *op
                    && zero_limbs.contains(&base)
                {
                    *op = Op::Const(dst, 0);
                    pruned_gather = true;
                }
            }
        }
        if !pruned_gather && !dropped_scatter {
            break;
        }
    }

    dedup_and_copy_prop(comb, fixed, slots);
    eliminate_dead_temps(comb, fixed, slots);
    dedup_and_copy_prop(edge, fixed, slots);
    eliminate_dead_temps(edge, fixed, slots);
}
