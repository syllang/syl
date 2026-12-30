//! Conditional word arithmetic for a single JIT phase or sparse partition.
//!
//! Only multiply, divide and remainder get branches. Selects themselves stay
//! branchless. An unselected value can be replaced with zero only when *all*
//! paths to a published word or observable operation pass a disabling select.
use super::{Frame, I64, InstBuilder, IntCC, JitStepOptions, MemFlags, Value};
use crate::{HwBinaryOp as B, fast_cpu::kernel::FastOp as Op};

fn counter(op: Op) -> Option<i32> {
    match op {
        Op::MulHigh { .. } => Some(-24),
        Op::Binary { op, .. } | Op::SignedBinary { op, .. } => match op {
            B::Mul => Some(-32),
            B::Div => Some(-16),
            B::Rem => Some(-8),
            _ => None,
        },
        _ => None,
    }
}

fn emit(frame: &mut Frame<'_, '_>, op: Op, count: bool) {
    if count && let Some(offset) = counter(op) {
        // JitStepper reserves a four-word prefix only in profiling mode.
        let flags = MemFlags::trusted();
        let n = frame.b.ins().load(I64, flags, frame.plane, offset);
        let n = frame.b.ins().iadd_imm(n, 1);
        frame.b.ins().store(flags, n, frame.plane, offset);
    }
    frame.execute(&[op]);
}

// Each consumer contributes one disjunct. Bound growth at reconvergent
// fan-out by weakening the condition, never by dropping a consumer.
type Term = Vec<(usize, bool)>;
#[derive(Clone, Default)]
enum Demand {
    #[default]
    Always,
    Paths(Vec<Term>),
}

impl Demand {
    fn gated(&self, version: usize, positive: bool) -> Self {
        let test = (version, positive);
        match self {
            Self::Always => Self::Paths(vec![vec![test]]),
            Self::Paths(paths) => {
                let mut paths = paths.clone();
                for term in &mut paths {
                    // Prefer the nearest selects (e.g. opcode, then enable).
                    term.truncate(7);
                    term.insert(0, test);
                }
                Self::Paths(paths)
            }
        }
    }

    fn include(&mut self, other: &Self) {
        if let Self::Paths(paths) = self {
            if let Self::Paths(extra) = other {
                for term in extra {
                    if !paths.contains(term) {
                        if paths.len() == 8 {
                            *self = Self::Always;
                            return;
                        }
                        paths.push(term.clone());
                    }
                }
            } else {
                *self = Self::Always;
            }
        }
    }
}

struct Plan {
    // A version is either an initial slot or slots + defining op index.
    args: Vec<[Option<usize>; 3]>,
    last: Vec<usize>,
    demand: Vec<Demand>,
    early: Vec<bool>,
}

fn plan(ops: &[Op], outputs: &[u64]) -> Plan {
    let slots = outputs.len();
    let mut last: Vec<_> = (0..slots).collect();
    let mut args = Vec::with_capacity(ops.len());
    let mut pure = vec![true; slots];
    let mut costly = vec![false; slots];
    for (i, &op) in ops.iter().enumerate() {
        let inputs = op.operands().map(|s| s.map(|slot| last[slot]));
        args.push(inputs);
        let expensive = counter(op).is_some();
        // Never move RAM reads, or allow an arithmetic node to decide its
        // own execution, even through a transitive dependency.
        pure.push(
            !expensive
                && !matches!(op, Op::Gather { .. })
                && inputs.iter().flatten().all(|&v| pure[v]),
        );
        costly.push(expensive || inputs.iter().flatten().any(|&v| costly[v]));
        if let Some(dst) = op.dst() {
            last[dst] = slots + i;
        }
    }

    let mut demand = vec![Demand::Paths(Vec::new()); ops.len()];
    for (&mask, &v) in outputs.iter().zip(&last) {
        if mask != 0 && v >= slots {
            demand[v - slots] = Demand::Always;
        }
    }
    let mut early = vec![false; slots + ops.len()];
    for (i, &op) in ops.iter().enumerate().rev() {
        if !costly[slots + i] {
            continue;
        }
        let needed = match op {
            Op::Check(..) | Op::Gather { .. } | Op::Scatter { .. } => Demand::Always,
            _ => demand[i].clone(),
        };
        for (arg, input) in args[i].into_iter().enumerate() {
            let Some(v) = input else { continue };
            if !costly[v] {
                continue;
            }
            let gate = match (op, arg) {
                (Op::Mux { .. }, 1 | 2) => Some((args[i][0].unwrap(), arg == 1)),
                // The original scatter, address and enable still execute.
                (Op::Scatter { .. }, 1) => Some((args[i][2].unwrap(), true)),
                _ => None,
            };
            if let Some((cond, sense)) = gate
                && pure[cond]
            {
                demand[v - slots].include(&needed.gated(cond, sense));
            } else {
                demand[v - slots].include(&needed);
            }
        }
        if counter(op).is_some()
            && let Demand::Paths(paths) = &needed
        {
            for &(cond, _) in paths.iter().flatten() {
                early[cond] = true;
            }
        }
    }
    // Select predicates may be defined *after* the arithmetic. Emit their
    // pure dependency cones once, in original topological order.
    for i in (0..ops.len()).rev() {
        if early[slots + i] {
            for &v in args[i].iter().flatten() {
                early[v] = true;
            }
        }
    }
    Plan {
        args,
        last,
        demand,
        early,
    }
}

fn guarded(frame: &mut Frame<'_, '_>, op: Op, paths: &[Term], values: &[Value], count: bool) {
    let dst = op.dst().unwrap();
    let zero = frame.imm(0);
    let mut any = None;
    for term in paths {
        let mut all = None;
        for &(v, positive) in term {
            let test = if positive {
                IntCC::NotEqual
            } else {
                IntCC::Equal
            };
            let bit = frame.b.ins().icmp_imm(test, values[v], 0);
            all = Some(match all {
                None => bit,
                Some(prev) => frame.b.ins().band(prev, bit),
            });
        }
        let bit = all.unwrap();
        any = Some(match any {
            None => bit,
            Some(prev) => frame.b.ins().bor(prev, bit),
        });
    }
    let Some(enabled) = any else {
        frame.values[dst] = zero;
        return;
    };
    let run = frame.b.create_block();
    let join = frame.b.create_block();
    let result = frame.b.append_block_param(join, I64);
    frame.b.ins().brif(enabled, run, &[], join, &[zero.into()]);
    frame.b.switch_to_block(run);
    emit(frame, op, count);
    let value = frame.read(dst);
    frame.b.ins().jump(join, &[value.into()]);
    frame.b.switch_to_block(join);
    frame.values[dst] = result;
}

pub(super) fn execute(
    frame: &mut Frame<'_, '_>,
    ops: &[Op],
    outputs: &[u64],
    options: JitStepOptions,
) {
    if !options.lazy || !ops.iter().any(|&op| counter(op).is_some()) {
        if options.count_arithmetic {
            for &op in ops {
                emit(frame, op, true);
            }
        } else {
            frame.execute(ops);
        }
        return;
    }
    let plan = plan(ops, outputs);
    let slots = outputs.len();
    let mut values = frame.values[..slots].to_vec();
    values.resize(slots + ops.len(), frame.failed);
    for early in [true, false] {
        for (i, &op) in ops.iter().enumerate() {
            if plan.early[slots + i] != early {
                continue;
            }
            // Restore the exact operand versions, including overlapping
            // slice merges and temporary slots recycled by the compiler.
            for (slot, v) in op.operands().into_iter().zip(plan.args[i]) {
                if let (Some(s), Some(id)) = (slot, v) {
                    frame.values[s] = values[id];
                }
            }
            if counter(op).is_some()
                && let Demand::Paths(paths) = &plan.demand[i]
            {
                guarded(frame, op, paths, &values, options.count_arithmetic);
            } else {
                emit(frame, op, options.count_arithmetic);
            }
            if let Some(dst) = op.dst() {
                values[slots + i] = frame.read(dst);
            }
        }
    }
    for (dst, version) in plan.last.into_iter().enumerate() {
        frame.values[dst] = values[version];
    }
}
