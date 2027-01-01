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
    memo_loads: Vec<usize>,
    loads_at: Vec<Vec<usize>>,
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

    /// Schedule each live-in `v{id}` (`1..self.first`) inside the common
    /// enclosing scope of all its uses, immediately before its first use
    /// (or before `memo` when used as a memo key in `memo.home`).
    pub(super) fn plan_late_loads(&mut self, ops: &[Op], inputs: &[usize]) {
        let first = self.first;
        let mut version = inputs.to_vec();
        let mut args = Vec::with_capacity(ops.len());
        for (i, &op) in ops.iter().enumerate() {
            args.push(op.operands().map(|s| s.map_or(0, |slot| version[slot])));
            version[op.dst().unwrap()] = first + i;
        }

        let mut final_scope = vec![0usize; ops.len()];
        let mut pos_in_scope = vec![0usize; ops.len()];
        let mut launched_by_pos = vec![0usize; self.scopes.len()];
        for (sid, scope) in self.scopes.iter().enumerate() {
            for (pos, &i) in scope.definitions.iter().enumerate() {
                final_scope[i] = sid;
                pos_in_scope[i] = pos;
                for child in self.arms[i] {
                    if child != 0 && self.scopes[child].work >= MIN_WORK {
                        launched_by_pos[child] = pos;
                    }
                }
            }
        }
        for scope in &mut self.scopes {
            scope.memo_loads.clear();
            scope.loads_at = vec![Vec::new(); scope.definitions.len()];
        }

        let mut input_home = vec![None::<usize>; first];
        for (i, deps) in args.iter().enumerate() {
            let s = final_scope[i];
            for &id in deps {
                if id != 0 && id < first {
                    let home = &mut input_home[id];
                    *home = Some(home.map_or(s, |old| common(&self.scopes, old, s)));
                }
            }
        }
        #[cfg(feature = "aot-prefix")]
        if let Some(memo) = &self.memo {
            for &id in &memo.keys {
                if id != 0 && id < first {
                    let home = &mut input_home[id];
                    *home =
                        Some(home.map_or(memo.home, |old| common(&self.scopes, old, memo.home)));
                }
            }
        }

        let mut min_pos = vec![usize::MAX; first];
        for (i, deps) in args.iter().enumerate() {
            for &id in deps {
                if id != 0 && id < first {
                    let home = input_home[id].unwrap();
                    let mut cur_scope = final_scope[i];
                    let mut cur_pos = pos_in_scope[i];
                    while cur_scope != home {
                        cur_pos = launched_by_pos[cur_scope];
                        cur_scope = self.scopes[cur_scope].parent;
                    }
                    min_pos[id] = min_pos[id].min(cur_pos);
                }
            }
        }

        for id in 1..first {
            let Some(home) = input_home[id] else {
                continue;
            };
            #[cfg(feature = "aot-prefix")]
            if self
                .memo
                .as_ref()
                .is_some_and(|m| m.home == home && m.keys.contains(&id))
            {
                self.scopes[home].memo_loads.push(id);
                continue;
            }
            let pos = min_pos[id];
            debug_assert!(pos < self.scopes[home].loads_at.len());
            self.scopes[home].loads_at[pos].push(id);
        }
    }

    /// Returns true if `op_idx` is emitted unconditionally in root scope 0
    /// (outside any guarded branch or prefix memo body).
    pub(super) fn is_unconditional_root_def(&self, op_idx: usize) -> bool {
        #[cfg(feature = "aot-prefix")]
        if self.memo.as_ref().is_some_and(|m| m.body[op_idx]) {
            return false;
        }
        self.scopes[0].definitions.binary_search(&op_idx).is_ok()
    }

    // Count emitted guards, not proposed scopes or runtime branch executions.
    pub(super) fn write(&self, c: &mut String, early_stores: &[Vec<usize>]) -> usize {
        self.block(c, 0, early_stores)
    }

    fn block(&self, c: &mut String, id: usize, early_stores: &[Vec<usize>]) -> usize {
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
        for &load_id in &scope.memo_loads {
            writeln!(c, "const U v{load_id}=p[{}];", load_id - 1).unwrap();
        }
        #[cfg(feature = "aot-prefix")]
        if let Some(memo) = &self.memo
            && memo.home == id
        {
            memo.write(c, self.first, &self.expressions);
        }
        for (pos, &i) in scope.definitions.iter().enumerate() {
            if let Some(loads) = scope.loads_at.get(pos) {
                for &load_id in loads {
                    writeln!(c, "const U v{load_id}=p[{}];", load_id - 1).unwrap();
                }
            }
            #[cfg(feature = "aot-prefix")]
            if self.memo.as_ref().is_some_and(|m| m.body[i]) {
                continue;
            }
            for child in self.arms[i] {
                if child != 0 && self.scopes[child].work >= MIN_WORK {
                    guards += self.block(c, child, early_stores);
                }
            }
            let value = self.first + i;
            let ty = if scope.gate.as_ref().is_some_and(|g| g.result == value) {
                ""
            } else {
                "const U "
            };
            writeln!(c, "{ty}v{value}={};", self.expressions[i]).unwrap();
            if id == 0 {
                for &slot in &early_stores[i] {
                    writeln!(c, "p[{slot}]=v{value};").unwrap();
                }
            }
        }
        if scope.gate.is_some() {
            c.push_str("}\n");
        }
        guards
    }
}
