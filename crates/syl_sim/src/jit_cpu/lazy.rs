//! Conditional word arithmetic for a single JIT phase or sparse partition.
//!
//! Only multiply, divide and remainder get branches. Selects themselves stay
//! branchless. An unselected value can be replaced with zero only when *all*
//! paths to a published word or observable operation pass a disabling select.
use super::{Frame, I64, InstBuilder, IntCC, JitStepOptions, MemFlags, Value};
use crate::{HwBinaryOp as B, fast_cpu::kernel::FastOp as Op};
use std::collections::HashMap;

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
#[derive(Clone, Default, PartialEq)]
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
    // Synchronous resets lower to separate one-bit extractions and, for
    // active-low, equality tests. Intern just these guard identities without
    // changing dataflow. Distinct source versions stay in separate domains.
    let mut canonical = last.clone();
    let mut guards = HashMap::new();
    for (i, &op) in ops.iter().enumerate() {
        let inputs = op.operands().map(|s| s.map(|slot| last[slot]));
        args.push(inputs);
        let key = match op {
            Op::Bits {
                shift: 0,
                mask: 1,
                merge: false,
                ..
            } => Some((canonical[inputs[0].unwrap()], None)),
            Op::Binary {
                op: B::Eq, mask: 1, ..
            } => Some((
                canonical[inputs[0].unwrap()],
                Some(canonical[inputs[1].unwrap()]),
            )),
            _ => None,
        };
        let id = slots + i;
        canonical.push(key.map_or(id, |k| *guards.entry(k).or_insert(id)));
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
                demand[v - slots].include(&needed.gated(canonical[cond], sense));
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

fn predicate(frame: &mut Frame<'_, '_>, paths: &[Term], values: &[Value]) -> Value {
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
    any.unwrap()
}

impl Plan {
    fn restore(&self, frame: &mut Frame<'_, '_>, values: &[Value], i: usize, op: Op) {
        // This also restores partial merges and recycled temporaries.
        for (slot, v) in op.operands().into_iter().zip(self.args[i]) {
            if let (Some(s), Some(id)) = (slot, v) {
                frame.values[s] = values[id];
            }
        }
    }

    // Share a guard only for nearby arithmetic with identical demand and
    // already available inputs. No arithmetic can consume a sibling's result.
    fn groups(&self, ops: &[Op]) -> Vec<Vec<usize>> {
        let slots = self.last.len();
        let mut groups = vec![Vec::new(); ops.len()];
        let mut taken = vec![false; ops.len()];
        for (i, &op) in ops.iter().enumerate() {
            if taken[i]
                || counter(op).is_none()
                || !matches!(&self.demand[i], Demand::Paths(p) if !p.is_empty())
            {
                continue;
            }
            groups[i].push(i);
            for j in i + 1..ops.len().min(i + 64) {
                if !taken[j]
                    && counter(ops[j]).is_some()
                    && self.demand[i] == self.demand[j]
                    && self.args[j]
                        .iter()
                        .flatten()
                        .all(|&v| v < slots + i || self.early[v])
                {
                    groups[i].push(j);
                    taken[j] = true;
                    if groups[i].len() == 8 {
                        break;
                    }
                }
            }
        }
        groups
    }

    fn guarded(
        &self,
        frame: &mut Frame<'_, '_>,
        ops: &[Op],
        group: &[usize],
        values: &mut [Value],
        count: bool,
    ) {
        let Demand::Paths(paths) = &self.demand[group[0]] else {
            unreachable!()
        };
        let enabled = predicate(frame, paths, values);
        let zero = frame.imm(0);
        let run = frame.b.create_block();
        let join = frame.b.create_block();
        let mut skipped = Vec::new();
        for &i in group {
            values[self.last.len() + i] = frame.b.append_block_param(join, I64);
            skipped.push(zero.into());
        }
        frame.b.ins().brif(enabled, run, &[], join, &skipped);
        frame.b.switch_to_block(run);
        let mut results = Vec::new();
        for &i in group {
            let op = ops[i];
            self.restore(frame, values, i, op);
            emit(frame, op, count);
            results.push(frame.read(op.dst().unwrap()).into());
        }
        frame.b.ins().jump(join, &results);
        frame.b.switch_to_block(join);
    }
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
    let groups = plan.groups(ops);
    let slots = outputs.len();
    let mut values = frame.values[..slots].to_vec();
    values.resize(slots + ops.len(), frame.failed);
    for early in [true, false] {
        for (i, &op) in ops.iter().enumerate() {
            if plan.early[slots + i] != early {
                continue;
            }
            if counter(op).is_some()
                && let Demand::Paths(paths) = &plan.demand[i]
            {
                if paths.is_empty() {
                    values[slots + i] = frame.imm(0);
                } else if !groups[i].is_empty() {
                    plan.guarded(
                        frame,
                        ops,
                        &groups[i],
                        &mut values,
                        options.count_arithmetic,
                    );
                }
                // Other members have already been lowered at the group leader.
                continue;
            }
            plan.restore(frame, &values, i, op);
            emit(frame, op, options.count_arithmetic);
            if let Some(dst) = op.dst() {
                values[slots + i] = frame.read(dst);
            }
        }
    }
    for (dst, version) in plan.last.into_iter().enumerate() {
        frame.values[dst] = values[version];
    }
}

#[cfg(test)]
mod tests;
