//! Cache at most one closed, side-effect-free region per full settle.
//! Selection uses only SSA operands and the actual emitted guard scopes.
use super::{MIN_WORK, Op, Plan, Scope, common};
use std::{collections::BTreeSet, fmt::Write};

#[cfg(test)]
mod tests;

const MAX_KEYS: usize = 32;
const MAX_OUTPUTS: usize = 128;
const MIN_RATIO: usize = 4;

pub(super) struct Memo {
    pub(super) home: usize,
    pub(super) body: Vec<bool>,
    pub(super) keys: BTreeSet<usize>,
    outputs: BTreeSet<usize>,
}

pub(in super::super) fn plan_prefix(
    c: &mut String,
    plan: &mut Option<Plan>,
    ops: &[Op],
    inputs: &[usize],
    outputs: &[u64],
) -> usize {
    let mut words = 0;
    if ops.len() >= MIN_WORK && ops.iter().all(|op| op.dst().is_some()) {
        let flat = plan.is_none();
        let schedule = plan.get_or_insert_with(|| Plan {
            first: inputs.len() + 1,
            scopes: vec![Scope {
                definitions: (0..ops.len()).collect(),
                ..Scope::default()
            }],
            arms: vec![[0; 2]; ops.len()],
            expressions: Vec::with_capacity(ops.len()),
            memo: None,
        });
        if let Some(memo) = select(schedule, ops, inputs, outputs) {
            words = 1 + memo.keys.len() + memo.outputs.len();
            writeln!(
                c,
                "/* aot-prefix scope={} keys={} outputs={} definitions={} */",
                memo.home,
                memo.keys.len(),
                memo.outputs.len(),
                memo.body.iter().filter(|&&v| v).count()
            )
            .unwrap();
            schedule.memo = Some(memo);
        } else if flat {
            *plan = None;
        }
    }
    writeln!(c, "/* aot-prefix phase=syl_full max-keys={MAX_KEYS} max-outputs={MAX_OUTPUTS} min-ratio={MIN_RATIO} words={words} */").unwrap();
    words
}

fn find(parent: &mut [usize], mut i: usize) -> usize {
    while parent[i] != i {
        parent[i] = parent[parent[i]];
        i = parent[i];
    }
    i
}

// None denotes a dynamic read, an unsupported expression, an oversized
// support set, or anything depending on one of them. v0 never needs a key.
fn roots(
    op: Op,
    args: [usize; 3],
    first: usize,
    prior: &[Option<Vec<usize>>],
) -> Option<Vec<usize>> {
    match op {
        Op::Const(..)
        | Op::Copy(..)
        | Op::Bits { .. }
        | Op::Mux { .. }
        | Op::Binary { .. }
        | Op::SignedBinary { .. }
        | Op::MulHigh { .. }
        | Op::Lookup { .. } => (),
        _ => return None,
    }
    let mut roots = Vec::new();
    for id in args {
        if id >= first {
            roots.extend_from_slice(prior[id - first].as_ref()?);
        } else if id != 0 {
            roots.push(id);
        }
    }
    roots.sort_unstable();
    roots.dedup();
    (roots.len() <= MAX_KEYS).then_some(roots)
}

fn select(plan: &Plan, ops: &[Op], inputs: &[usize], published: &[u64]) -> Option<Memo> {
    let first = plan.first;
    let n = ops.len();
    let mut version = inputs.to_vec();
    let mut args = Vec::with_capacity(n);
    let mut support = Vec::with_capacity(n);
    let mut parent: Vec<_> = (0..n).collect();
    let mut sizes = vec![0usize; n];
    for (i, &op) in ops.iter().enumerate() {
        let deps = op.operands().map(|s| s.map_or(0, |slot| version[slot]));
        args.push(deps);
        version[op.dst()?] = first + i;
        support.push(roots(op, deps, first, &support));
        if !support[i].as_ref().is_some_and(|r| r.len() >= 2) {
            continue;
        }
        // A ubiquitous constant or a single-source alias should not connect
        // otherwise independent regions.
        sizes[i] = 1;
        for id in deps {
            if let Some(j) = id.checked_sub(first) {
                let root = find(&mut parent, j);
                if root != i && sizes[root] != 0 {
                    parent[root] = i;
                    sizes[i] += sizes[root];
                    sizes[root] = 0;
                }
            }
        }
    }
    let best = (0..n).rev().max_by_key(|&i| sizes[i])?;
    if sizes[best] == 0 {
        return None;
    }
    let mut body = vec![false; n];
    let mut uses = vec![0usize; n];
    let mut all = BTreeSet::new();
    for i in (0..n).rev() {
        if find(&mut parent, i) == best || uses[i] != 0 {
            all.extend(support[i].as_ref()?.iter().copied());
            if all.len() > MAX_KEYS {
                return None;
            }
            body[i] = true;
            for id in args[i] {
                if id >= first {
                    uses[id - first] += 1;
                }
            }
        }
    }
    for i in (0..n).rev() {
        if !body[i] || uses[i] != 0 {
            continue;
        }
        let mut deps = args[i];
        deps.sort_unstable();
        let mut prev = 0;
        let mut sources = 0;
        for id in deps {
            if id >= first && id != prev && !support[id - first].as_ref()?.is_empty() {
                sources += 1;
            }
            prev = id;
        }
        if sources <= 1 {
            body[i] = false;
            for id in deps {
                if id >= first {
                    uses[id - first] -= 1;
                }
            }
        }
    }
    let mut owner = vec![0; n];
    let mut counts = vec![0usize; plan.scopes.len()];
    for (id, scope) in plan.scopes.iter().enumerate() {
        for &i in &scope.definitions {
            owner[i] = id;
            counts[id] += usize::from(body[i]);
        }
    }
    let home = (0..counts.len()).rev().max_by_key(|&id| counts[id])?;
    for i in 0..n {
        body[i] &= owner[i] == home;
    }
    let mut keys = BTreeSet::new();
    let mut outputs = BTreeSet::new();
    let mut work = 0;
    for i in 0..n {
        if body[i] {
            // Never displace a child branch or its conditionally assigned result.
            if plan.arms[i]
                .iter()
                .any(|&s| s != 0 && plan.scopes[s].work >= MIN_WORK)
                || plan.scopes[home]
                    .gate
                    .as_ref()
                    .is_some_and(|g| g.result == first + i)
            {
                return None;
            }
            if !support[i].as_ref()?.is_empty()
                && !matches!(
                    ops[i],
                    Op::Const(..)
                        | Op::Copy(..)
                        | Op::Bits {
                            shift: 0,
                            merge: false,
                            ..
                        }
                )
            {
                work += 1;
            }
        }
        for id in args[i] {
            if id == 0 {
                continue;
            }
            let local = id >= first && body[id - first];
            if !body[i] && local {
                outputs.insert(id);
            } else if body[i] && !local {
                // The cone scheduler ensures each strict ancestor dependency
                // dominates entry to this arm. Sibling and child results do not.
                if id >= first {
                    let scope = owner[id - first];
                    if scope == home || common(&plan.scopes, home, scope) != scope {
                        return None;
                    }
                }
                keys.insert(id);
            }
        }
    }
    for (&id, &mask) in version.iter().zip(published) {
        if mask != 0 && id >= first && body[id - first] {
            outputs.insert(id);
        }
    }
    if keys.is_empty()
        || keys.len() > MAX_KEYS
        || outputs.is_empty()
        || outputs.len() > MAX_OUTPUTS
        || work < MIN_RATIO * (keys.len() + outputs.len())
    {
        return None;
    }
    Some(Memo {
        home,
        body,
        keys,
        outputs,
    })
}

impl Memo {
    pub(super) fn write(&self, c: &mut String, first: usize, expressions: &[String]) {
        // p[0..first-1] contains all original words. The per-stepper suffix
        // contains validity, complete input versions, then all live exits.
        writeln!(c, "U *memo=p+{};", first - 1).unwrap();
        for id in &self.outputs {
            writeln!(c, "U v{id};").unwrap();
        }
        c.push_str("if (memo[0]");
        for (k, id) in self.keys.iter().enumerate() {
            write!(c, " && memo[{}]==v{id}", k + 1).unwrap();
        }
        c.push_str(") {\n");
        let base = 1 + self.keys.len();
        for (k, id) in self.outputs.iter().enumerate() {
            writeln!(c, "v{id}=memo[{}];", base + k).unwrap();
        }
        c.push_str("} else {\n");
        for (i, &member) in self.body.iter().enumerate() {
            if member {
                let id = first + i;
                let ty = if self.outputs.contains(&id) {
                    ""
                } else {
                    "const U "
                };
                writeln!(c, "{ty}v{id}={};", expressions[i]).unwrap();
            }
        }
        for (k, id) in self.keys.iter().enumerate() {
            writeln!(c, "memo[{}]=v{id};", k + 1).unwrap();
        }
        for (k, id) in self.outputs.iter().enumerate() {
            writeln!(c, "memo[{}]=v{id};", base + k).unwrap();
        }
        c.push_str("memo[0]=1;\n}\n");
    }
}
