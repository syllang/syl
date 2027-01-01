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
pub(super) const MAX_DEPTH: usize = 3;
pub(super) const MIN_WORK: usize = 64;

// Bind the policy to the source-based cache key even if no gates are emitted.
#[cfg(feature = "aot-cone")]
pub(super) fn write_header(c: &mut String) {
    writeln!(c, "/* aot-cone depth={MAX_DEPTH} min-work={MIN_WORK} */").unwrap();
}

pub(super) struct Gate {
    pub(super) predicate: usize,
    pub(super) result: usize,
    pub(super) when_true: bool,
    pub(super) bit: bool,
}

#[derive(Default)]
pub(super) struct Scope {
    pub(super) parent: usize,
    pub(super) depth: usize,
    pub(super) work: usize,
    pub(super) gate: Option<Gate>,
    pub(super) definitions: Vec<usize>,
    pub(super) memo_loads: Vec<(usize, usize)>,
    pub(super) loads_at: Vec<Vec<(usize, usize)>>,
    pub(super) exit_loads: Vec<(usize, usize)>,
}

pub(super) fn common(scopes: &[Scope], mut a: usize, mut b: usize) -> usize {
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
    pub(super) first: usize,
    pub(super) scopes: Vec<Scope>,
    pub(super) arms: Vec<[usize; 2]>,
    pub(super) expressions: Vec<String>,
    #[cfg(feature = "aot-prefix")]
    pub(super) memos: Vec<prefix::Memo>,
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
            memos: Vec::new(),
        })
    }

    pub(super) fn push(&mut self, rhs: String) {
        self.expressions.push(rhs);
    }

    pub(super) fn is_in_any_memo(&self, op_idx: usize) -> bool {
        #[cfg(feature = "aot-prefix")]
        {
            self.memos.iter().any(|m| m.body[op_idx])
        }
        #[cfg(not(feature = "aot-prefix"))]
        {
            let _ = op_idx;
            false
        }
    }

    /// Schedule each live-in `v{id}` (`1..self.first`) and each memo output
    /// inside the common enclosing scope of all its uses, immediately before
    /// its first use (or before the memo check when used as a memo key).
    pub(super) fn plan_late_loads(&mut self, ops: &[Op], inputs: &[usize], outputs: &[u64]) {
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
            scope.exit_loads.clear();
        }

        let in_memo: Vec<bool> = (0..ops.len()).map(|i| self.is_in_any_memo(i)).collect();

        // 1) Schedule raw live-in loads (1..first).
        let mut input_home = vec![None::<usize>; first];
        for (i, deps) in args.iter().enumerate() {
            if in_memo[i] {
                continue;
            }
            let s = final_scope[i];
            for &id in deps {
                if id != 0 && id < first {
                    let home = &mut input_home[id];
                    *home = Some(home.map_or(s, |old| common(&self.scopes, old, s)));
                }
            }
        }
        #[cfg(feature = "aot-prefix")]
        for memo in &self.memos {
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
            if in_memo[i] {
                continue;
            }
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
        #[cfg(feature = "aot-prefix")]
        let mut input_memo_load = vec![false; first];
        #[cfg(feature = "aot-prefix")]
        for memo in &self.memos {
            for &id in &memo.keys {
                if id != 0 && id < first {
                    let home = input_home[id].unwrap();
                    if memo.home == home {
                        input_memo_load[id] = true;
                    } else {
                        let mut cur_scope = memo.home;
                        let mut cur_pos = 0;
                        while cur_scope != home {
                            cur_pos = launched_by_pos[cur_scope];
                            cur_scope = self.scopes[cur_scope].parent;
                        }
                        min_pos[id] = min_pos[id].min(cur_pos);
                    }
                }
            }
        }

        for id in 1..first {
            let Some(home) = input_home[id] else {
                continue;
            };
            #[cfg(feature = "aot-prefix")]
            if input_memo_load[id] {
                self.scopes[home].memo_loads.push((id, id - 1));
                continue;
            }
            let pos = min_pos[id];
            debug_assert!(pos < self.scopes[home].loads_at.len());
            self.scopes[home].loads_at[pos].push((id, id - 1));
        }

        // 2) Schedule memo output loads at their dominating consumer sites.
        #[cfg(feature = "aot-prefix")]
        if !self.memos.is_empty() {
            let mut published_def = vec![false; ops.len()];
            for (&id, &mask) in version.iter().zip(outputs) {
                if mask != 0 && id >= first {
                    published_def[id - first] = true;
                }
            }
            let mut op_consumers: Vec<Vec<usize>> = vec![Vec::new(); ops.len()];
            for (i, deps) in args.iter().enumerate() {
                if in_memo[i] {
                    continue;
                }
                for &id in deps {
                    if id >= first && in_memo[id - first] {
                        op_consumers[id - first].push(i);
                    }
                }
            }
            let memos_len = self.memos.len();
            for m_idx in 0..memos_len {
                let offset = self.memos[m_idx].offset;
                let base = offset + 1 + self.memos[m_idx].keys.len();
                let outs: Vec<usize> = self.memos[m_idx].outputs.iter().copied().collect();
                for (out_pos, out_id) in outs.into_iter().enumerate() {
                    let p_slot = base + out_pos;
                    let mut out_home: Option<usize> = None;
                    for &consumer in &op_consumers[out_id - first] {
                        let s = final_scope[consumer];
                        out_home =
                            Some(out_home.map_or(s, |old| common(&self.scopes, old, s)));
                    }
                    for (k, m2) in self.memos.iter().enumerate() {
                        if k != m_idx && m2.keys.contains(&out_id) {
                            out_home = Some(
                                out_home
                                    .map_or(m2.home, |old| common(&self.scopes, old, m2.home)),
                            );
                        }
                    }
                    if published_def[out_id - first] {
                        out_home = Some(0);
                    }
                    let Some(out_home) = out_home else {
                        continue;
                    };
                    let mut needs_memo_load = false;
                    let mut out_min_pos = usize::MAX;
                    for &consumer in &op_consumers[out_id - first] {
                        let mut cur_scope = final_scope[consumer];
                        let mut cur_pos = pos_in_scope[consumer];
                        while cur_scope != out_home {
                            cur_pos = launched_by_pos[cur_scope];
                            cur_scope = self.scopes[cur_scope].parent;
                        }
                        out_min_pos = out_min_pos.min(cur_pos);
                    }
                    for (k, m2) in self.memos.iter().enumerate() {
                        if k != m_idx && m2.keys.contains(&out_id) {
                            if m2.home == out_home {
                                needs_memo_load = true;
                            } else {
                                let mut cur_scope = m2.home;
                                let mut cur_pos = 0;
                                while cur_scope != out_home {
                                    cur_pos = launched_by_pos[cur_scope];
                                    cur_scope = self.scopes[cur_scope].parent;
                                }
                                out_min_pos = out_min_pos.min(cur_pos);
                            }
                        }
                    }
                    if needs_memo_load {
                        self.scopes[out_home].memo_loads.push((out_id, p_slot));
                    } else if out_min_pos < usize::MAX {
                        self.scopes[out_home].loads_at[out_min_pos].push((out_id, p_slot));
                    } else {
                        self.scopes[0].exit_loads.push((out_id, p_slot));
                    }
                }
            }
        }
        #[cfg(not(feature = "aot-prefix"))]
        let _ = outputs;
    }

    /// Returns true if `op_idx` is emitted unconditionally in root scope 0
    /// (outside any guarded branch or prefix memo body).
    pub(super) fn is_unconditional_root_def(&self, op_idx: usize) -> bool {
        if self.is_in_any_memo(op_idx) {
            return false;
        }
        self.scopes[0].definitions.binary_search(&op_idx).is_ok()
    }

    /// Emit any standalone cold memo miss helpers before the phase function.
    /// Returns the number of cone guards emitted inside those helpers.
    pub(super) fn write_helpers(&self, c: &mut String) -> usize {
        #[cfg(feature = "aot-prefix")]
        {
            let mut guards = 0;
            for (m_idx, memo) in self.memos.iter().enumerate() {
                if memo.should_outline(self.first) {
                    guards += memo.write_cold_helper(c, m_idx, self);
                }
            }
            guards
        }
        #[cfg(not(feature = "aot-prefix"))]
        {
            let _ = c;
            0
        }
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
        for &(load_id, p_slot) in &scope.memo_loads {
            writeln!(c, "const U v{load_id}=p[{p_slot}];").unwrap();
        }
        #[cfg(feature = "aot-prefix")]
        for (m_idx, memo) in self.memos.iter().enumerate() {
            if memo.home == id {
                guards += memo.write_check(c, m_idx, self);
            }
        }
        for (pos, &i) in scope.definitions.iter().enumerate() {
            if let Some(loads) = scope.loads_at.get(pos) {
                for &(load_id, p_slot) in loads {
                    writeln!(c, "const U v{load_id}=p[{p_slot}];").unwrap();
                }
            }
            if self.is_in_any_memo(i) {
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
        for &(load_id, p_slot) in &scope.exit_loads {
            writeln!(c, "const U v{load_id}=p[{p_slot}];").unwrap();
        }
        if scope.gate.is_some() {
            c.push_str("}\n");
        }
        guards
    }
}
