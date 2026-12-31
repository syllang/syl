//! Sink purely combinational definitions into the common enclosing branch of
//! all their uses. The normal emitter supplies the exact same C expressions.
//! Publication, input snapshots and RAM reads stay unconditional.
use super::FastOp as Op;
use crate::HwBinaryOp as B;
use std::fmt::Write;

#[cfg(feature = "aot-prefix")]
mod prefix;
#[cfg(feature = "aot-prefix")]
pub(super) use prefix::plan_prefix;

#[cfg(all(test, feature = "aot-cone"))]
mod tests;

// Bound generated nesting and avoid adding a branch for every tiny select.
const MAX_DEPTH: usize = 3;
const MIN_WORK: usize = 64;

// Bind the policy to the source-based cache key even if no gates are emitted.
#[cfg(feature = "aot-cone")]
pub(super) fn write_header(c: &mut String) {
    writeln!(c, "/* aot-cone depth={MAX_DEPTH} min-work={MIN_WORK} */").unwrap();
}

struct Gate {
    predicate: usize,
    result: usize,
    when_true: bool,
    bit: bool,
}

#[derive(Default)]
struct Scope {
    parent: usize,
    depth: usize,
    work: usize,
    gate: Option<Gate>,
    definitions: Vec<usize>,
}

fn common(scopes: &[Scope], mut a: usize, mut b: usize) -> usize {
    while a != b {
        if scopes[a].depth >= scopes[b].depth {
            a = scopes[a].parent;
        } else {
            b = scopes[b].parent;
        }
    }
    a
}

fn gate(op: Op, arg: usize, predicate: usize, result: usize) -> Option<Gate> {
    let (when_true, bit) = match (op, arg) {
        (Op::Mux { .. }, 1 | 2) => (arg == 1, false),
        (Op::Binary { op: B::AndAnd, .. }, 1) => (true, false),
        (Op::Binary { op: B::OrOr, .. }, 1) => (false, false),
        // Only the low bit is observed, even when the input is not Boolean.
        (
            Op::Binary {
                op: B::BitAnd,
                mask: 1,
                ..
            },
            1,
        ) => (true, true),
        (
            Op::Binary {
                op: B::BitOr,
                mask: 1,
                ..
            },
            1,
        ) => (false, true),
        _ => return None,
    };
    Some(Gate {
        predicate,
        result,
        when_true,
        bit,
    })
}

pub(super) struct Plan {
    first: usize,
    scopes: Vec<Scope>,
    arms: Vec<[usize; 2]>,
    expressions: Vec<String>,
    #[cfg(feature = "aot-prefix")]
    memo: Option<prefix::Memo>,
}

impl Plan {
    pub(super) fn new(ops: &[Op], inputs: &[usize], outputs: &[u64]) -> Option<Self> {
        // A phase with a store, check or stop retains its original order.
        if !cfg!(feature = "aot-cone")
            || ops.len() < MIN_WORK
            || ops.iter().any(|op| op.dst().is_none())
        {
            return None;
        }
        let first = inputs.len() + 1;
        let mut version = inputs.to_vec();
        let mut args = Vec::with_capacity(ops.len());
        for (i, &op) in ops.iter().enumerate() {
            args.push(op.operands().map(|s| s.map_or(0, |slot| version[slot])));
            version[op.dst()?] = first + i;
        }
        let mut owner = vec![None; ops.len()];
        for (&id, &mask) in version.iter().zip(outputs) {
            if mask != 0 && id >= first {
                owner[id - first] = Some(0);
            }
        }

        let mut scopes = vec![Scope::default()];
        let mut arms = vec![[0; 2]; ops.len()];
        // Uses are visited before definitions. A predicate always belongs to
        // its enclosing scope or an ancestor, so it cannot depend on code
        // conditional on itself. The definitions of a merged word include
        // its old destination, exactly as in FastOp::operands.
        for (i, &op) in ops.iter().enumerate().rev() {
            let parent = if matches!(op, Op::Gather { .. }) {
                0
            } else {
                owner[i].unwrap_or(0)
            };
            owner[i] = Some(parent);
            if !matches!(
                op,
                Op::Const(..)
                    | Op::Copy(..)
                    | Op::Bits {
                        shift: 0,
                        merge: false,
                        ..
                    }
            ) {
                scopes[parent].work += 1;
            }
            for (arg, &id) in args[i].iter().enumerate() {
                if id < first {
                    continue;
                }
                let mut scope = parent;
                if arg > 0
                    && scopes[parent].depth < MAX_DEPTH
                    && let Some(gate) = gate(op, arg, args[i][0], id)
                {
                    scope = scopes.len();
                    arms[i][arg - 1] = scope;
                    scopes.push(Scope {
                        parent,
                        depth: scopes[parent].depth + 1,
                        gate: Some(gate),
                        ..Default::default()
                    });
                }
                let home = &mut owner[id - first];
                *home = Some(home.map_or(scope, |old| common(&scopes, old, scope)));
            }
        }
        for id in (1..scopes.len()).rev() {
            let parent = scopes[id].parent;
            scopes[parent].work += scopes[id].work;
        }
        if !scopes.iter().skip(1).any(|s| s.work >= MIN_WORK) {
            return None;
        }
        for (i, scope) in owner.into_iter().enumerate() {
            let mut id = scope.unwrap_or(0);
            while id != 0 && scopes[id].work < MIN_WORK {
                id = scopes[id].parent;
            }
            scopes[id].definitions.push(i);
        }
        Some(Self {
            first,
            scopes,
            arms,
            expressions: Vec::with_capacity(ops.len()),
            #[cfg(feature = "aot-prefix")]
            memo: None,
        })
    }

    pub(super) fn push(&mut self, rhs: String) {
        self.expressions.push(rhs);
    }

    // Count emitted guards, not proposed scopes or runtime branch executions.
    pub(super) fn write(&self, c: &mut String) -> usize {
        self.block(c, 0)
    }

    fn block(&self, c: &mut String, id: usize) -> usize {
        let mut guards = 0;
        let scope = &self.scopes[id];
        // A scope has one outgoing use, the selected operand of its gate.
        // Zero on the other path is masked by the original gate expression.
        if let Some(gate) = &scope.gate {
            guards += 1;
            let test = if gate.when_true { "!=" } else { "==" };
            let mask = if gate.bit { " & 1ULL" } else { "" };
            writeln!(
                c,
                "U v{}=0; if ((v{}{mask}) {test} 0) {{",
                gate.result, gate.predicate
            )
            .unwrap();
        }
        #[cfg(feature = "aot-prefix")]
        if let Some(memo) = &self.memo
            && memo.home == id
        {
            memo.write(c, self.first, &self.expressions);
        }
        for &i in &scope.definitions {
            #[cfg(feature = "aot-prefix")]
            if self.memo.as_ref().is_some_and(|m| m.body[i]) {
                continue;
            }
            for child in self.arms[i] {
                if child != 0 && self.scopes[child].work >= MIN_WORK {
                    guards += self.block(c, child);
                }
            }
            let value = self.first + i;
            let ty = if scope.gate.as_ref().is_some_and(|g| g.result == value) {
                ""
            } else {
                "const U "
            };
            writeln!(c, "{ty}v{value}={};", self.expressions[i]).unwrap();
        }
        if scope.gate.is_some() {
            c.push_str("}\n");
        }
        guards
    }
}
