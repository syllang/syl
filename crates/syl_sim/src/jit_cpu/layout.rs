//! Optional transformations for a single straight-line stepper phase.
use super::{Frame, offset};
use crate::{HwBinaryOp as B, fast_cpu::kernel::FastOp as Op};
use cranelift_codegen::ir::{InstBuilder, MemFlags, Value, condcodes::IntCC, types::I64};
use std::collections::HashMap;

#[cfg(test)]
mod tests;

/// Keep unchanged state in its existing plane word across feedback calls.
/// Only register and synchronous-read state may use this path. Their locations
/// are disjoint from indexed RAM and unique within this commit.
pub(super) fn store(frame: &mut Frame<'_, '_>, slot: usize, old: Option<Value>) {
    let next = frame.read(slot);
    let old = old.unwrap_or_else(|| {
        frame
            .b
            .ins()
            .load(I64, MemFlags::trusted(), frame.plane, offset(slot))
    });
    if next == old {
        return;
    }
    let write = frame.b.create_block();
    let resume = frame.b.create_block();
    let changed = frame.b.ins().icmp(IntCC::NotEqual, next, old);
    frame.b.ins().brif(changed, write, &[], resume, &[]);
    frame.b.switch_to_block(write);
    frame.store(slot, next);
    frame.b.ins().jump(resume, &[]);
    frame.b.switch_to_block(resume);
}

// Inputs refer to value numbers, never raw writable slot addresses.
#[derive(PartialEq, Eq, Hash)]
enum Expr {
    Const(u64),
    Bits(usize, i32, u64, Option<usize>),
    Binary(std::mem::Discriminant<B>, usize, usize, u64),
    Signed(std::mem::Discriminant<B>, usize, usize, u32),
    Mux(usize, usize, usize),
    Lookup(usize, usize, u32, u64, u32, u64, u64),
}

fn args(op: B, x: usize, y: usize) -> (usize, usize) {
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

fn expression(op: Op, number: impl Fn(usize) -> usize) -> Option<Expr> {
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
            let (x, y) = args(op, number(a), number(b));
            Expr::Binary(std::mem::discriminant(&op), x, y, mask)
        }
        Op::SignedBinary {
            a, b, op, width, ..
        } => {
            let (x, y) = args(op, number(a), number(b));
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
        // RAM reads get fresh numbers even for identical addresses. Checks,
        // writes and future operations are never merged.
        _ => return None,
    })
}

/// Value-number repeated pure cones without allocating more plane slots.
/// Sparse maps keep per-partition work proportional to the number of ops,
/// independent of RAM capacity. Copies are SSA aliases in lower::Frame.
pub(super) fn dedup(ops: &[Op], outputs: &[u64]) -> Vec<Op> {
    let mut slots = HashMap::new();
    let mut resident = HashMap::new();
    let mut expressions = HashMap::new();
    let mut result = Vec::with_capacity(ops.len());
    for (i, &op) in ops.iter().enumerate() {
        let Some(dst) = op.dst() else {
            result.push(op);
            continue;
        };
        let number = |s| slots.get(&s).copied().unwrap_or(s);
        let fresh = outputs.len() + i;
        let value = match op {
            Op::Copy(_, s) => number(s),
            Op::Mux { a, b, .. } if number(a) == number(b) => number(a),
            Op::Bits {
                source,
                shift: 0,
                mask: u64::MAX,
                ..
            } => number(source),
            _ => match expression(op, number) {
                Some(key) => *expressions.entry(key).or_insert(fresh),
                None => fresh,
            },
        };
        // A temporary can be overwritten between two equivalent cones.
        // Recompute if the last known representative has been clobbered.
        let representative = resident
            .get(&value)
            .copied()
            .or_else(|| (value < outputs.len()).then_some(value));
        let lowered = match representative {
            Some(s) if number(s) == value => Op::Copy(dst, s),
            _ => op,
        };
        result.push(lowered);
        slots.insert(dst, value);
        resident.insert(value, dst);
    }
    result
}
