//! Cache up to `MAX_REGIONS` disjoint, closed, side-effect-free regions per
//! full settle. Selection uses only SSA operands and the actual emitted guard
//! scopes.
use super::{MIN_WORK, Op, Plan, Scope, common};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write,
};

#[cfg(test)]
mod tests;

const MAX_REGIONS: usize = 4;
const MAX_KEYS: usize = 24;
const MAX_OUTPUTS: usize = 128;
const MIN_RATIO: usize = 4;
const MIN_WORK_PER_EXTRA_KEY: usize = 8;
const COLD_OUTLINE_WORK: usize = 200;

pub(in super::super) struct Memo {
    pub(in super::super) home: usize,
    pub(in super::super) offset: usize,
    pub(in super::super) body: Vec<bool>,
    pub(in super::super) owned_scopes: Vec<bool>,
    pub(in super::super) keys: BTreeSet<usize>,
    pub(in super::super) outputs: BTreeSet<usize>,
    pub(in super::super) const_deps: Vec<(usize, u64)>,
    pub(in super::super) copy_key_deps: Vec<(usize, usize)>,
    pub(in super::super) work: usize,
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
            memos: Vec::new(),
        });
        let memos = select_all(schedule, ops, inputs, outputs);
        if !memos.is_empty() {
            let mut next_offset = schedule.first - 1;
            for mut memo in memos {
                memo.offset = next_offset;
                let region_words = 1 + memo.keys.len() + memo.outputs.len();
                next_offset += region_words;
                words += region_words;
                writeln!(
                    c,
                    "/* aot-prefix scope={} keys={} outputs={} definitions={} work={} offset={} */",
                    memo.home,
                    memo.keys.len(),
                    memo.outputs.len(),
                    memo.body.iter().filter(|&&v| v).count(),
                    memo.work,
                    memo.offset,
                )
                .unwrap();
                schedule.memos.push(memo);
            }
        } else if flat {
            *plan = None;
        }
    }
    writeln!(
        c,
        "/* aot-prefix phase=syl_full regions={} max-regions={MAX_REGIONS} max-keys={MAX_KEYS} max-outputs={MAX_OUTPUTS} min-ratio={MIN_RATIO} words={words} */",
        plan.as_ref().map_or(0, |p| p.memos.len())
    )
    .unwrap();
    words
}

fn find(parent: &mut [usize], mut i: usize) -> usize {
    while parent[i] != i {
        parent[i] = parent[parent[i]];
        i = parent[i];
    }
    i
}

fn is_work(op: Op) -> bool {
    !matches!(
        op,
        Op::Const(..)
            | Op::Copy(..)
            | Op::Bits {
                shift: 0,
                merge: false,
                ..
            }
    )
}

fn is_subset(sub: &[usize], sup: &[usize]) -> bool {
    if sub.len() > sup.len() {
        return false;
    }
    let mut j = 0;
    for &x in sub {
        while j < sup.len() && sup[j] < x {
            j += 1;
        }
        if j == sup.len() || sup[j] != x {
            return false;
        }
        j += 1;
    }
    true
}

fn union_sorted(a: &[usize], b: &[usize]) -> Vec<usize> {
    let mut out = Vec::with_capacity(a.len() + b.len());
    let (mut i, mut j) = (0, 0);
    while i < a.len() && j < b.len() {
        match a[i].cmp(&b[j]) {
            std::cmp::Ordering::Less => {
                out.push(a[i]);
                i += 1;
            }
            std::cmp::Ordering::Greater => {
                out.push(b[j]);
                j += 1;
            }
            std::cmp::Ordering::Equal => {
                out.push(a[i]);
                i += 1;
                j += 1;
            }
        }
    }
    out.extend_from_slice(&a[i..]);
    out.extend_from_slice(&b[j..]);
    out
}

fn is_disjoint(a: &[usize], b: &[usize]) -> bool {
    let (mut i, mut j) = (0, 0);
    while i < a.len() && j < b.len() {
        match a[i].cmp(&b[j]) {
            std::cmp::Ordering::Less => i += 1,
            std::cmp::Ordering::Greater => j += 1,
            std::cmp::Ordering::Equal => return false,
        }
    }
    true
}

fn union_len(a: &[usize], b: &[usize]) -> usize {
    let (mut i, mut j, mut count) = (0, 0, 0);
    while i < a.len() && j < b.len() {
        match a[i].cmp(&b[j]) {
            std::cmp::Ordering::Less => i += 1,
            std::cmp::Ordering::Greater => j += 1,
            std::cmp::Ordering::Equal => {
                i += 1;
                j += 1;
            }
        }
        count += 1;
    }
    count + (a.len() - i) + (b.len() - j)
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

fn can_own_subtree(
    plan: &Plan,
    scope_id: usize,
    body: &[bool],
    ineligible: &[bool],
    support: &[Option<Vec<usize>>],
) -> bool {
    for &i in &plan.scopes[scope_id].definitions {
        let zero_root = support[i].as_deref().is_some_and(|s| s.is_empty());
        if !body[i] && !(zero_root && !ineligible[i]) {
            return false;
        }
        for &child in &plan.arms[i] {
            if child != 0
                && plan.scopes[child].work >= MIN_WORK
                && !can_own_subtree(plan, child, body, ineligible, support)
            {
                return false;
            }
        }
    }
    true
}

fn mark_owned_subtree(plan: &Plan, scope_id: usize, owned: &mut [bool], body: &mut [bool]) {
    owned[scope_id] = true;
    for &i in &plan.scopes[scope_id].definitions {
        body[i] = true;
        for &child in &plan.arms[i] {
            if child != 0 && plan.scopes[child].work >= MIN_WORK {
                mark_owned_subtree(plan, child, owned, body);
            }
        }
    }
}

struct Context<'a> {
    plan: &'a Plan,
    ops: &'a [Op],
    published: &'a [u64],
    version: Vec<usize>,
    args: Vec<[usize; 3]>,
    support: Vec<Option<Vec<usize>>>,
    owner: Vec<usize>,
}

fn select_all(plan: &Plan, ops: &[Op], inputs: &[usize], published: &[u64]) -> Vec<Memo> {
    let first = plan.first;
    let n = ops.len();
    let mut version = inputs.to_vec();
    let mut args = Vec::with_capacity(n);
    let mut support = Vec::with_capacity(n);
    for (i, &op) in ops.iter().enumerate() {
        let deps = op.operands().map(|s| s.map_or(0, |slot| version[slot]));
        args.push(deps);
        let Some(dst) = op.dst() else {
            return Vec::new();
        };
        version[dst] = first + i;
        support.push(roots(op, deps, first, &support));
    }
    let mut owner = vec![0usize; n];
    for (sid, scope) in plan.scopes.iter().enumerate() {
        for &i in &scope.definitions {
            owner[i] = sid;
        }
    }
    let ctx = Context {
        plan,
        ops,
        published,
        version,
        args,
        support,
        owner,
    };

    let mut claimed = vec![false; n];
    let mut memos = Vec::new();
    for _ in 0..MAX_REGIONS {
        let Some(memo) = select_one(&ctx, &claimed) else {
            break;
        };
        for (i, &m) in memo.body.iter().enumerate() {
            claimed[i] |= m;
        }
        memos.push(memo);
    }
    memos
}

fn select_one(ctx: &Context<'_>, claimed: &[bool]) -> Option<Memo> {
    let first = ctx.plan.first;
    let n = ctx.ops.len();

    // Exclude ops already claimed by an earlier region or transitively
    // dependent on one so all regions remain independent and acyclic.
    let mut ineligible = vec![false; n];
    for i in 0..n {
        if claimed[i]
            || ctx.args[i]
                .iter()
                .any(|&id| id >= first && ineligible[id - first])
        {
            ineligible[i] = true;
        }
    }

    // Group eligible non-empty support ops by exact root set.
    let mut distinct_map: BTreeMap<&[usize], (usize, usize)> = BTreeMap::new();
    let mut eligible = vec![false; n];
    for i in 0..n {
        if ineligible[i] {
            continue;
        }
        let Some(r) = ctx.support[i].as_deref() else {
            continue;
        };
        if r.is_empty() || r.len() > MAX_KEYS {
            continue;
        }
        eligible[i] = true;
        let w = usize::from(is_work(ctx.ops[i]));
        distinct_map
            .entry(r)
            .and_modify(|e| e.1 += w)
            .or_insert((i, w));
    }
    if distinct_map.is_empty() {
        return None;
    }

    let mut candidates: BTreeSet<Vec<usize>> = BTreeSet::new();
    let mut distinct_work: Vec<(&[usize], usize)> = Vec::with_capacity(distinct_map.len());
    let mut parent: Vec<usize> = (0..n).collect();
    let mut comp_roots: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut comp_work = vec![0usize; n];
    for (&r, &(rep, w)) in &distinct_map {
        if w >= MIN_WORK / 2 {
            candidates.insert(r.to_vec());
        }
        distinct_work.push((r, w));
        comp_roots[rep] = r.to_vec();
        comp_work[rep] = w;
    }
    for i in 0..n {
        if !eligible[i] {
            continue;
        }
        let r = ctx.support[i].as_deref().unwrap();
        let rep = distinct_map[r].0;
        parent[i] = rep;
    }

    // Also run incremental bounded-root union-find along dataflow edges in
    // ascending order of combined root count, snapshotting every component
    // root set once its accumulated work reaches MIN_WORK.
    let mut edges: Vec<(usize, usize, usize)> = Vec::new();
    for i in 0..n {
        if !eligible[i] {
            continue;
        }
        let ri = ctx.support[i].as_deref().unwrap();
        for id in ctx.args[i] {
            if let Some(j) = id.checked_sub(first)
                && eligible[j]
            {
                let rj = ctx.support[j].as_deref().unwrap();
                let ulen = union_len(ri, rj);
                if ulen <= MAX_KEYS {
                    edges.push((ulen, j, i));
                }
            }
        }
    }
    edges.sort_unstable();
    for _pass in 0..3 {
        let mut changed = false;
        for &(_, j, i) in &edges {
            let rj = find(&mut parent, j);
            let ri = find(&mut parent, i);
            if rj == ri {
                continue;
            }
            let ulen = union_len(&comp_roots[rj], &comp_roots[ri]);
            if ulen > MAX_KEYS {
                continue;
            }
            let wj = comp_work[rj];
            let wi = comp_work[ri];
            if wj >= MIN_WORK
                && wi >= MIN_WORK
                && is_disjoint(&comp_roots[rj], &comp_roots[ri])
            {
                continue;
            }
            let extra_j = ulen - comp_roots[rj].len();
            let extra_i = ulen - comp_roots[ri].len();
            if wj >= MIN_WORK && extra_j > 0 && wi < extra_j * MIN_WORK_PER_EXTRA_KEY {
                continue;
            }
            if wi >= MIN_WORK && extra_i > 0 && wj < extra_i * MIN_WORK_PER_EXTRA_KEY {
                continue;
            }
            let merged = union_sorted(&comp_roots[rj], &comp_roots[ri]);
            parent[rj] = ri;
            comp_roots[ri] = merged;
            comp_work[ri] += comp_work[rj];
            comp_work[rj] = 0;
            changed = true;
            if comp_work[ri] >= MIN_WORK {
                candidates.insert(comp_roots[ri].clone());
            }
        }
        if !changed {
            break;
        }
    }

    let mut best: Option<((usize, usize), Memo)> = None;
    for rf in &candidates {
        let upper_work: usize = distinct_work
            .iter()
            .filter(|(s, _)| is_subset(s, rf))
            .map(|&(_, w)| w)
            .sum();
        if upper_work < MIN_WORK {
            continue;
        }
        let Some(memo) = build_memo(ctx, rf, &ineligible)
            .or_else(|| build_memo_single_scope(ctx, rf, &ineligible))
        else {
            continue;
        };
        // Prefer high work per key (tight, high-hit-rate cones over bloated ones).
        let score = (memo.work * 1000 / (memo.keys.len() + 2), memo.work);
        if best.as_ref().is_none_or(|(old, _)| score > *old) {
            best = Some((score, memo));
        }
    }
    best.map(|(_, memo)| memo)
}

fn build_memo(ctx: &Context<'_>, rf: &[usize], ineligible: &[bool]) -> Option<Memo> {
    let plan = ctx.plan;
    let first = plan.first;
    let n = ctx.ops.len();

    let mut body = vec![false; n];
    for i in 0..n {
        if ineligible[i] {
            continue;
        }
        if let Some(s) = ctx.support[i].as_deref()
            && !s.is_empty()
            && is_subset(s, rf)
        {
            body[i] = true;
        }
    }

    // Identify child scopes completely contained inside this region. If a body
    // op launches an active child scope that cannot be owned, exclude the op;
    // any invalid foreign dependency is rejected by the final closure check.
    let mut owned_scopes = vec![false; plan.scopes.len()];
    for i in 0..n {
        if !body[i] {
            continue;
        }
        let mut ok = true;
        for &child in &plan.arms[i] {
            if child != 0
                && plan.scopes[child].work >= MIN_WORK
                && !can_own_subtree(plan, child, &body, ineligible, &ctx.support)
            {
                ok = false;
                break;
            }
        }
        if !ok {
            body[i] = false;
        } else {
            for &child in &plan.arms[i] {
                if child != 0 && plan.scopes[child].work >= MIN_WORK {
                    mark_owned_subtree(plan, child, &mut owned_scopes, &mut body);
                }
            }
        }
    }

    // Never hoist the conditionally assigned gate result of an active non-owned scope.
    for (sid, scope) in plan.scopes.iter().enumerate() {
        if sid != 0
            && scope.work >= MIN_WORK
            && !owned_scopes[sid]
            && let Some(gate) = &scope.gate
        {
            let r = gate.result - first;
            if body[r] {
                body[r] = false;
            }
        }
    }

    // Pull in zero-root (constant-only) ancestors used inside body:
    // - Op::Const only if exclusively used inside body (shared Op::Const stays
    //   out via const_deps without wasting key/output words).
    // - Non-Const zero-root expressions (e.g. Copy(const), Bits(v0)) are always
    //   pulled in backward so they never fail same-scope dominance.
    let mut const_outside_use = vec![false; n];
    for i in 0..n {
        if body[i] {
            continue;
        }
        for id in ctx.args[i] {
            if let Some(j) = id.checked_sub(first)
                && matches!(ctx.ops[j], Op::Const(..))
            {
                const_outside_use[j] = true;
            }
        }
    }
    for (&id, &mask) in ctx.version.iter().zip(ctx.published) {
        if mask != 0
            && let Some(j) = id.checked_sub(first)
            && matches!(ctx.ops[j], Op::Const(..))
        {
            const_outside_use[j] = true;
        }
    }
    for i in (0..n).rev() {
        if !body[i] {
            continue;
        }
        for id in ctx.args[i] {
            if let Some(j) = id.checked_sub(first)
                && !body[j]
                && !ineligible[j]
                && ctx.support[j].as_deref().is_some_and(|s| s.is_empty())
            {
                if matches!(ctx.ops[j], Op::Const(..)) && const_outside_use[j] {
                    continue;
                }
                body[j] = true;
            }
        }
    }

    // Exclude raw-live-in Copy aliases that have external/published uses so we
    // never waste memo output slots re-exporting an unchanged input key.
    let mut raw_copy_outside = vec![false; n];
    for i in 0..n {
        if body[i] {
            continue;
        }
        for id in ctx.args[i] {
            if let Some(j) = id.checked_sub(first)
                && matches!(ctx.ops[j], Op::Copy(..))
                && ctx.args[j][0] != 0
                && ctx.args[j][0] < first
            {
                raw_copy_outside[j] = true;
            }
        }
    }
    for (&id, &mask) in ctx.version.iter().zip(ctx.published) {
        if mask != 0
            && let Some(j) = id.checked_sub(first)
            && matches!(ctx.ops[j], Op::Copy(..))
            && ctx.args[j][0] != 0
            && ctx.args[j][0] < first
        {
            raw_copy_outside[j] = true;
        }
    }
    for i in 0..n {
        if body[i] && raw_copy_outside[i] && !owned_scopes[ctx.owner[i]] {
            body[i] = false;
        }
    }

    // Compute internal use counts and outside-use flags.
    let mut uses = vec![0usize; n];
    let mut outside_use = vec![false; n];
    for i in 0..n {
        for id in ctx.args[i] {
            if let Some(j) = id.checked_sub(first)
                && body[j]
            {
                if body[i] {
                    uses[j] += 1;
                } else {
                    outside_use[j] = true;
                }
            }
        }
    }
    for (&id, &mask) in ctx.version.iter().zip(ctx.published) {
        if mask != 0
            && let Some(j) = id.checked_sub(first)
            && body[j]
        {
            outside_use[j] = true;
        }
    }
    // Peel leaves outside owned child scopes when peeling either costs zero work
    // (Copy/Const/zero-shift mask) or strictly reduces exported outputs (single
    // shared local source whose use count > 1 or already exported outside body).
    for i in (0..n).rev() {
        if !body[i] || uses[i] != 0 || owned_scopes[ctx.owner[i]] {
            continue;
        }
        if plan.arms[i]
            .iter()
            .any(|&c| c != 0 && plan.scopes[c].work >= MIN_WORK)
        {
            continue;
        }
        let mut deps = ctx.args[i];
        deps.sort_unstable();
        let mut prev = 0;
        let mut sources = 0;
        let mut sole_src = None;
        for id in deps {
            if id >= first
                && id != prev
                && body[id - first]
                && ctx.support[id - first]
                    .as_deref()
                    .is_some_and(|s| !s.is_empty())
            {
                sources += 1;
                sole_src = Some(id - first);
            }
            prev = id;
        }
        let should_peel = if !is_work(ctx.ops[i]) {
            sources <= 1
        } else if sources == 0 {
            true
        } else if sources == 1
            && let Some(src) = sole_src
        {
            uses[src] > 1 || outside_use[src]
        } else {
            false
        };
        if should_peel {
            body[i] = false;
            for id in ctx.args[i] {
                if let Some(j) = id.checked_sub(first)
                    && body[j]
                {
                    uses[j] -= 1;
                    outside_use[j] = true;
                }
            }
        }
    }

    // Prune non-owned descendant scopes whose hoisted ops do not pay for their
    // own exported output slots (leaving them inside their own aot-cone guard).
    let mut non_owned_scopes: BTreeSet<usize> = BTreeSet::new();
    for i in 0..n {
        if body[i] && !owned_scopes[ctx.owner[i]] {
            non_owned_scopes.insert(ctx.owner[i]);
        }
    }
    if non_owned_scopes.len() > 1 {
        let mut provisional_home: Option<usize> = None;
        for &sc in &non_owned_scopes {
            provisional_home =
                Some(provisional_home.map_or(sc, |old| common(&plan.scopes, old, sc)));
        }
        let ph = provisional_home.unwrap();
        let mut sc_work: BTreeMap<usize, usize> = BTreeMap::new();
        let mut sc_outs: BTreeMap<usize, BTreeSet<usize>> = BTreeMap::new();
        for i in 0..n {
            if body[i]
                && ctx.owner[i] != ph
                && !owned_scopes[ctx.owner[i]]
                && ctx.support[i].as_deref().is_some_and(|s| !s.is_empty())
                && is_work(ctx.ops[i])
            {
                *sc_work.entry(ctx.owner[i]).or_default() += 1;
            }
            for id in ctx.args[i] {
                if let Some(j) = id.checked_sub(first)
                    && !body[i]
                    && body[j]
                    && ctx.owner[j] != ph
                    && !owned_scopes[ctx.owner[j]]
                {
                    sc_outs.entry(ctx.owner[j]).or_default().insert(id);
                }
            }
        }
        let mut drop_scopes: BTreeSet<usize> = BTreeSet::new();
        for &sc in &non_owned_scopes {
            if sc == ph {
                continue;
            }
            let w = sc_work.get(&sc).copied().unwrap_or(0);
            let o = sc_outs.get(&sc).map_or(0, BTreeSet::len);
            if o > 0 && w < MIN_RATIO * o {
                drop_scopes.insert(sc);
            }
        }
        if !drop_scopes.is_empty() {
            for i in 0..n {
                if body[i] && drop_scopes.contains(&ctx.owner[i]) {
                    body[i] = false;
                }
            }
        }
    }

    // Home is the deepest common enclosing scope of all ops in body.
    let mut home: Option<usize> = None;
    for i in 0..n {
        if body[i] {
            let sc = ctx.owner[i];
            home = Some(home.map_or(sc, |old| common(&plan.scopes, old, sc)));
        }
    }
    let home = home?;
    if let Some(gate) = &plan.scopes[home].gate
        && body[gate.result - first]
    {
        return None;
    }

    let mut keys = BTreeSet::new();
    let mut outputs = BTreeSet::new();
    let mut const_deps = BTreeMap::new();
    let mut copy_key_deps = BTreeMap::new();
    let mut work = 0usize;
    for i in 0..n {
        if body[i] {
            for &child in &plan.arms[i] {
                if child != 0 && plan.scopes[child].work >= MIN_WORK && !owned_scopes[child] {
                    return None;
                }
            }
            if ctx.support[i].as_deref().is_some_and(|s| !s.is_empty()) && is_work(ctx.ops[i]) {
                work += 1;
            }
        }
        for id in ctx.args[i] {
            if id == 0 {
                continue;
            }
            let local = id >= first && body[id - first];
            if !body[i] && local {
                if owned_scopes[ctx.owner[id - first]] {
                    return None;
                }
                outputs.insert(id);
            } else if body[i] && !local {
                if id >= first {
                    let j = id - first;
                    if let Op::Const(_, val) = ctx.ops[j] {
                        const_deps.insert(id, val);
                        continue;
                    }
                    if matches!(ctx.ops[j], Op::Copy(..))
                        && ctx.args[j][0] != 0
                        && ctx.args[j][0] < first
                    {
                        let raw = ctx.args[j][0];
                        copy_key_deps.insert(id, raw);
                        keys.insert(raw);
                        continue;
                    }
                    let sc = ctx.owner[j];
                    if sc == home || common(&plan.scopes, home, sc) != sc {
                        return None;
                    }
                }
                keys.insert(id);
            }
        }
    }
    for (&id, &mask) in ctx.version.iter().zip(ctx.published) {
        if mask != 0 && id >= first && body[id - first] {
            if owned_scopes[ctx.owner[id - first]] {
                return None;
            }
            outputs.insert(id);
        }
    }
    if work < MIN_WORK
        || keys.is_empty()
        || keys.len() > MAX_KEYS
        || outputs.is_empty()
        || outputs.len() > MAX_OUTPUTS
        || work < MIN_RATIO * (keys.len() + outputs.len())
    {
        return None;
    }
    Some(Memo {
        home,
        offset: 0,
        body,
        owned_scopes,
        keys,
        outputs,
        const_deps: const_deps.into_iter().collect(),
        copy_key_deps: copy_key_deps.into_iter().collect(),
        work,
    })
}

/// Fallback when an all-scopes candidate exceeds `MAX_OUTPUTS`: restrict the
/// candidate to its single highest-work scope (never hoisting across guards).
fn build_memo_single_scope(ctx: &Context<'_>, rf: &[usize], ineligible: &[bool]) -> Option<Memo> {
    let plan = ctx.plan;
    let first = plan.first;
    let n = ctx.ops.len();
    let mut scope_work = vec![0usize; plan.scopes.len()];
    for i in 0..n {
        if !ineligible[i]
            && ctx.support[i]
                .as_deref()
                .is_some_and(|s| !s.is_empty() && is_subset(s, rf))
            && is_work(ctx.ops[i])
        {
            scope_work[ctx.owner[i]] += 1;
        }
    }
    let dom = (0..scope_work.len())
        .rev()
        .max_by_key(|&sid| scope_work[sid])?;
    if scope_work[dom] < MIN_WORK {
        return None;
    }
    let mut masked_inelig = ineligible.to_vec();
    for i in 0..n {
        if ctx.owner[i] != dom {
            masked_inelig[i] = true;
        }
    }
    let _ = first;
    build_memo(ctx, rf, &masked_inelig)
}

impl Memo {
    pub(in super::super) fn should_outline(&self, first: usize) -> bool {
        self.work >= COLD_OUTLINE_WORK && self.keys.iter().all(|&id| id < first)
    }

    pub(in super::super) fn total_words(&self) -> usize {
        1 + self.keys.len() + self.outputs.len()
    }

    /// Emit a standalone `noinline` helper function for large raw-keyed memo
    /// regions so miss recomputation never bloats `syl_full`'s hot L1I
    /// footprint or register allocation. Narrow-key (`<= 4` keys) memos stay in
    /// `.text.hot`; wide-key memos are placed in `.text.cold`. Returns the
    /// number of cone guards emitted.
    pub(super) fn write_cold_helper(
        &self,
        c: &mut String,
        memo_idx: usize,
        plan: &Plan,
    ) -> usize {
        let attrs = if self.keys.len() <= 4 {
            "static __attribute__((noinline, section(\".text.hot\")))"
        } else {
            "static __attribute__((noinline, cold, section(\".text.cold\")))"
        };
        writeln!(c, "{attrs} void syl_full_memo_{memo_idx}(U * __restrict p) {{").unwrap();
        c.push_str("const U v0=0;\n");
        for &id in &self.keys {
            writeln!(c, "const U v{id}=p[{}];", id - 1).unwrap();
        }
        let guards = self.write_miss_body_to(c, plan, &format!("p+{}", self.offset));
        c.push_str("}\n");
        guards
    }

    /// Emit a standalone `noinline` staged miss helper for batch mode when a
    /// large raw-keyed memo region depends on driven inputs.
    pub(in super::super) fn write_staged_cold_helper(
        &self,
        c: &mut String,
        memo_idx: usize,
        plan: &Plan,
        driven_keys: &BTreeSet<usize>,
    ) -> usize {
        let attrs = if self.keys.len() <= 4 {
            "static __attribute__((noinline, section(\".text.hot\")))"
        } else {
            "static __attribute__((noinline, cold, section(\".text.cold\")))"
        };
        write!(
            c,
            "{attrs} void syl_batch_memo_{memo_idx}(const U * __restrict p, U * __restrict memo_out"
        )
        .unwrap();
        for &id in &self.keys {
            if driven_keys.contains(&id) {
                write!(c, ", U v{id}").unwrap();
            }
        }
        c.push_str(") {\nconst U v0=0;\n");
        for &id in &self.keys {
            if !driven_keys.contains(&id) {
                writeln!(c, "const U v{id}=p[{}];", id - 1).unwrap();
            }
        }
        let guards = self.write_miss_body_to(c, plan, "memo_out");
        c.push_str("}\n");
        guards
    }

    /// Emit the hot hit check inside `syl_full` (and inline miss body when not
    /// outlined). Returns the number of cone guards emitted inline.
    pub(super) fn write_check(&self, c: &mut String, memo_idx: usize, plan: &Plan) -> usize {
        writeln!(c, "{{\nU *memo=p+{};", self.offset).unwrap();
        c.push_str("if (__builtin_expect(!(memo[0]");
        for (k, id) in self.keys.iter().enumerate() {
            write!(c, " && memo[{}]==v{id}", k + 1).unwrap();
        }
        c.push_str("), 0)) {\n");
        let guards = if self.should_outline(plan.first) {
            writeln!(c, "syl_full_memo_{memo_idx}(p);").unwrap();
            0
        } else {
            self.write_miss_body_to(c, plan, &format!("p+{}", self.offset))
        };
        c.push_str("}\n}\n");
        guards
    }

    pub(in super::super) fn write_miss_body_to(
        &self,
        c: &mut String,
        plan: &Plan,
        out_expr: &str,
    ) -> usize {
        let mut guards = 0;
        for &(id, val) in &self.const_deps {
            writeln!(c, "const U v{id}={val}ULL;").unwrap();
        }
        for &(id, raw) in &self.copy_key_deps {
            writeln!(c, "const U v{id}=v{raw};").unwrap();
        }
        let mut owner = vec![0usize; self.body.len()];
        for (sid, scope) in plan.scopes.iter().enumerate() {
            for &i in &scope.definitions {
                owner[i] = sid;
            }
        }
        for (i, &member) in self.body.iter().enumerate() {
            if !member || self.owned_scopes[owner[i]] {
                continue;
            }
            for &child in &plan.arms[i] {
                if child != 0 && plan.scopes[child].work >= MIN_WORK && self.owned_scopes[child] {
                    guards += self.write_owned_scope(c, child, plan);
                }
            }
            let id = plan.first + i;
            writeln!(c, "const U v{id}={};", plan.expressions[i]).unwrap();
        }
        if out_expr != "memo_out" {
            writeln!(c, "U *memo_out={out_expr};").unwrap();
        }
        for (k, id) in self.keys.iter().enumerate() {
            writeln!(c, "memo_out[{}]=v{id};", k + 1).unwrap();
        }
        let base = 1 + self.keys.len();
        for (k, id) in self.outputs.iter().enumerate() {
            writeln!(c, "memo_out[{}]=v{id};", base + k).unwrap();
        }
        c.push_str("memo_out[0]=1;\n");
        guards
    }

    fn write_owned_scope(&self, c: &mut String, scope_id: usize, plan: &Plan) -> usize {
        let mut guards = 0;
        let scope = &plan.scopes[scope_id];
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
        for &i in &scope.definitions {
            for &child in &plan.arms[i] {
                if child != 0 && plan.scopes[child].work >= MIN_WORK {
                    guards += self.write_owned_scope(c, child, plan);
                }
            }
            let value = plan.first + i;
            let ty = if scope.gate.as_ref().is_some_and(|g| g.result == value) {
                ""
            } else {
                "const U "
            };
            writeln!(c, "{ty}v{value}={};", plan.expressions[i]).unwrap();
        }
        if scope.gate.is_some() {
            c.push_str("}\n");
        }
        guards
    }
}
