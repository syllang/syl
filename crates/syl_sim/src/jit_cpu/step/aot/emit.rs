//! Match jit_cpu/lower.rs. Only emit static identifiers and decimal numbers.
//! Phases containing `Scatter` snapshot live inputs upfront before any RAM
//! operation; `Scatter`-free phases emit late input loads at dominating use
//! sites. Unconditional non-RAM outputs whose canonical alias roots are safe
//! to publish early write back at the root definition; remaining outputs store
//! at phase exit.
use super::super::FastOp as Op;
use crate::HwBinaryOp as B;
use std::fmt::Write;

pub(super) const HEADER: &str = r#"#include <stdint.h>
typedef uint64_t U;
typedef int64_t I;
static inline I extend(U x, unsigned n) { return (I)(x << n) >> n; }
static inline U sdiv64(I x, I y) {
    return !y ? 0 : x == INT64_MIN && y == -1 ? (U)x : (U)(x / y);
}
static inline U srem64(I x, I y) {
    return !y || (x == INT64_MIN && y == -1) ? 0 : (U)(x % y);
}
"#;

pub(super) fn binary_expr(op: B, x: &str, y: &str, signed: bool) -> String {
    let token = match op {
        B::Add => "+",
        B::Sub => "-",
        B::Mul => "*",
        B::BitAnd => "&",
        B::BitOr => "|",
        B::BitXor => "^",
        B::AndAnd => "&&",
        B::OrOr => "||",
        B::Lt => "<",
        B::LtEq => "<=",
        B::Gt => ">",
        B::GtEq => ">=",
        B::Eq => "==",
        B::NotEq => "!=",
        B::Div if signed => return format!("sdiv64({x},{y})"),
        B::Rem if signed => return format!("srem64({x},{y})"),
        B::Div => return format!("{y} ? {x}/{y} : 0"),
        B::Rem => return format!("{y} ? {x}%{y} : 0"),
        B::Shl => return format!("{y}<64 ? {x}<<{y} : 0"),
        B::Shr => return format!("{y}<64 ? {x}>>{y} : 0"),
        B::AShr => return format!("{x}>>({y}<64 ? {y} : 63)"),
        _ => unreachable!("validated FastOp"),
    };
    format!("{x} {token} {y}")
}

fn hi_mask(max_val: u64) -> u64 {
    if max_val == 0 {
        0
    } else {
        u64::MAX >> max_val.leading_zeros()
    }
}

pub(super) fn format_comb_rhs(
    op: Op,
    ids: &[usize],
    known_mask: &[u64],
) -> Option<(String, u64)> {
    let v = |slot: usize| format!("v{}", ids[slot]);
    let res = match op {
        Op::Const(_, n) => (format!("{n}ULL"), n),
        Op::Copy(_, s) => (v(s), known_mask[ids[s]]),
        Op::Bits {
            dst,
            source,
            shift,
            mask,
            merge,
        } => {
            let token = if shift < 0 { ">>" } else { "<<" };
            let n = shift.unsigned_abs();
            assert!(n < 64);
            let mut bits = format!("(({} {token} {n}) & {mask}ULL)", v(source));
            let s_mask = known_mask[ids[source]];
            let shifted = if shift >= 0 { s_mask << n } else { s_mask >> n };
            let mut res_mask = shifted & mask;
            if merge {
                write!(bits, " | ({} & {}ULL)", v(dst), !mask).unwrap();
                res_mask |= known_mask[ids[dst]] & !mask;
            }
            (bits, res_mask)
        }
        Op::Binary { a, b, op, mask, .. } => {
            let ma = known_mask[ids[a]];
            let mb = known_mask[ids[b]];
            let res_mask = match op {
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
                format!("({}) & {mask}ULL", binary_expr(op, &v(a), &v(b), false)),
                res_mask,
            )
        }
        Op::SignedBinary {
            a, b, op, width, ..
        } => {
            assert!((1..=64).contains(&width));
            let n = 64 - width;
            let extend = |s| format!("extend({},{n})", v(s));
            let y = if op == B::AShr { v(b) } else { extend(b) };
            let width_mask = u64::MAX >> n;
            let res_mask = if matches!(op, B::Lt | B::LtEq | B::Gt | B::GtEq) {
                1
            } else {
                width_mask
            };
            (
                format!(
                    "(U)({}) & {width_mask}ULL",
                    binary_expr(op, &extend(a), &y, true),
                ),
                res_mask,
            )
        }
        Op::MulHigh { a, b, .. } => (
            format!("((__uint128_t){} * {}) >> 64", v(a), v(b)),
            u64::MAX,
        ),
        Op::Mux { cond, a, b, .. } => (
            format!("{} ? {} : {}", v(cond), v(a), v(b)),
            known_mask[ids[a]] | known_mask[ids[b]],
        ),
        Op::Lookup { a, b, table, .. } => {
            let bits = table.a_bits;
            let key = format!(
                "((({} & {}ULL) | ({} << {bits})) & {}ULL)",
                v(a),
                (1u64 << bits) - 1,
                v(b),
                table.input_mask
            );
            (
                format!(
                    "({}ULL >> ({key} << {})) & {}ULL",
                    table.values, table.stride, table.output_mask
                ),
                table.output_mask,
            )
        }
        Op::Gather {
            base,
            depth,
            address,
            ..
        } => {
            let addr = v(address);
            let expr = if depth > 0 && known_mask[ids[address]] < depth as u64 {
                format!("p[{base}+{addr}]")
            } else {
                format!("{addr}<{depth} ? p[{base}+{addr}] : 0")
            };
            (expr, u64::MAX)
        }
        Op::Scatter { .. } | Op::Check(..) | Op::Stop => return None,
    };
    Some(res)
}

pub(super) const DEFAULT_PHASE_ATTRS: &str = "__attribute__((visibility(\"default\")))";
pub(super) const COLD_PHASE_ATTRS: &str =
    "__attribute__((visibility(\"default\"), section(\".text.cold\")))";

#[cfg(test)]
pub(super) fn phase(
    c: &mut String,
    name: &str,
    ops: &[Op],
    inputs: &[u64],
    outputs: &[u64],
) -> usize {
    phase_with_masks(c, name, ops, inputs, outputs, &[])
}

#[cfg(test)]
pub(super) fn phase_with_masks(
    c: &mut String,
    name: &str,
    ops: &[Op],
    inputs: &[u64],
    outputs: &[u64],
    slot_masks: &[u64],
) -> usize {
    phase_with_masks_attrs(
        c,
        name,
        DEFAULT_PHASE_ATTRS,
        ops,
        inputs,
        outputs,
        slot_masks,
    )
}

pub(super) fn phase_with_masks_attrs(
    c: &mut String,
    name: &str,
    attrs: &str,
    ops: &[Op],
    inputs: &[u64],
    outputs: &[u64],
    slot_masks: &[u64],
) -> usize {
    if name == "syl_edge"
        && super::edge_opt::try_emit(c, attrs, ops, inputs, outputs, slot_masks)
    {
        return 0;
    }
    emit_phase_inner(
        c,
        name,
        attrs,
        true,
        ops,
        inputs,
        outputs,
        slot_masks,
        None,
    )
}

#[cfg(all(test, any(feature = "aot-cone", feature = "aot-prefix")))]
pub(super) fn phase_with_masks_and_plan(
    c: &mut String,
    name: &str,
    ops: &[Op],
    inputs: &[u64],
    outputs: &[u64],
    slot_masks: &[u64],
) -> (usize, Option<super::cone::Plan>) {
    phase_with_masks_and_plan_attrs(
        c,
        name,
        DEFAULT_PHASE_ATTRS,
        ops,
        inputs,
        outputs,
        slot_masks,
    )
}

#[cfg(any(feature = "aot-cone", feature = "aot-prefix"))]
pub(super) fn phase_with_masks_and_plan_attrs(
    c: &mut String,
    name: &str,
    attrs: &str,
    ops: &[Op],
    inputs: &[u64],
    outputs: &[u64],
    slot_masks: &[u64],
) -> (usize, Option<super::cone::Plan>) {
    let mut saved_plan = None;
    let memo_words = emit_phase_inner(
        c,
        name,
        attrs,
        true,
        ops,
        inputs,
        outputs,
        slot_masks,
        Some(&mut saved_plan),
    );
    (memo_words, saved_plan)
}

pub(super) fn phase_helper(
    c: &mut String,
    name: &str,
    ops: &[Op],
    inputs: &[u64],
    outputs: &[u64],
    slot_masks: &[u64],
) {
    let _ = emit_phase_inner(
        c,
        name,
        "static __attribute__((noinline, cold, section(\".text.cold\")))",
        false,
        ops,
        inputs,
        outputs,
        slot_masks,
        None,
    );
}

#[allow(clippy::too_many_arguments)]
fn emit_phase_inner(
    c: &mut String,
    name: &str,
    attrs: &str,
    emit_markers: bool,
    ops: &[Op],
    inputs: &[u64],
    outputs: &[u64],
    slot_masks: &[u64],
    #[cfg(any(feature = "aot-cone", feature = "aot-prefix"))]
    out_plan: Option<&mut Option<super::cone::Plan>>,
    #[cfg(not(any(feature = "aot-cone", feature = "aot-prefix")))]
    _out_plan: Option<&mut Option<()>>,
) -> usize {
    let mut fn_buf = String::new();
    let c_out = c;
    let c = &mut fn_buf;
    writeln!(
        c,
        "{attrs} U {name}(U * __restrict p) {{\nU f=UINT64_MAX;\nconst U v0=0;"
    )
    .unwrap();
    let late_load = !ops.iter().any(|op| matches!(op, Op::Scatter { .. }));
    let mut ids = vec![0; inputs.len()];
    let mut known_mask = vec![0u64; inputs.len() + ops.len() + 1];
    for (slot, &live) in inputs.iter().enumerate() {
        if live != 0 {
            ids[slot] = slot + 1;
            known_mask[slot + 1] = slot_masks.get(slot).copied().unwrap_or(u64::MAX);
            if !late_load {
                writeln!(c, "const U v{}=p[{slot}];", slot + 1).unwrap();
            }
        }
    }
    #[cfg(any(feature = "aot-cone", feature = "aot-prefix"))]
    let mut plan = super::cone::Plan::new(ops, &ids, outputs);
    #[cfg(feature = "aot-prefix")]
    let memo_words = if name == "syl_full" {
        super::cone::plan_prefix(c, &mut plan, ops, &ids, outputs)
    } else {
        0
    };
    #[cfg(not(feature = "aot-prefix"))]
    let memo_words = 0;
    #[cfg(any(feature = "aot-cone", feature = "aot-prefix"))]
    let use_plan = if let Some(plan) = &mut plan {
        if late_load {
            plan.plan_late_loads(ops, &ids, outputs);
        }
        true
    } else {
        false
    };
    #[cfg(not(any(feature = "aot-cone", feature = "aot-prefix")))]
    let use_plan = false;

    // Schedule early output writebacks right after each output's canonical root
    // definition to collapse register live ranges and stack spills.
    let mut ram_ranges = Vec::new();
    let mut sim_ids = ids.clone();
    let mut canon: Vec<usize> = (0..=inputs.len() + ops.len()).collect();
    for (index, &op) in ops.iter().enumerate() {
        match op {
            Op::Gather { base, depth, .. } | Op::Scatter { base, depth, .. } if depth > 0 => {
                ram_ranges.push((base, base + depth));
            }
            _ => {}
        }
        if let Some(dst) = op.dst() {
            let id = inputs.len() + index + 1;
            if let Op::Copy(_, src) = op {
                canon[id] = canon[sim_ids[src]];
            }
            sim_ids[dst] = id;
        }
    }
    let mut early_stores = vec![Vec::new(); ops.len()];
    let mut emitted_store = vec![false; outputs.len()];
    for (slot, &final_id) in sim_ids.iter().enumerate() {
        if outputs[slot] == 0 || final_id <= inputs.len() {
            continue;
        }
        if ram_ranges.iter().any(|&(lo, hi)| slot >= lo && slot < hi) {
            continue;
        }
        if late_load && inputs[slot] != 0 {
            continue;
        }
        let root_id = canon[final_id];
        if root_id <= inputs.len() {
            continue;
        }
        let root_idx = root_id - inputs.len() - 1;
        #[cfg(any(feature = "aot-cone", feature = "aot-prefix"))]
        let ok = plan
            .as_ref()
            .is_none_or(|p| p.is_unconditional_root_def(root_idx));
        #[cfg(not(any(feature = "aot-cone", feature = "aot-prefix")))]
        let ok = true;
        if ok {
            early_stores[root_idx].push(slot);
            emitted_store[slot] = true;
        }
    }

    let mut loaded = vec![!late_load; inputs.len()];
    for (index, &op) in ops.iter().enumerate() {
        if late_load && !use_plan {
            for slot in op.operands().into_iter().flatten() {
                if ids[slot] == slot + 1 && !loaded[slot] {
                    writeln!(c, "const U v{}=p[{slot}];", slot + 1).unwrap();
                    loaded[slot] = true;
                }
            }
        }
        let v = |slot: usize| format!("v{}", ids[slot]);
        let (rhs, out_mask) = match format_comb_rhs(op, &ids, &known_mask) {
            Some(pair) => pair,
            None => match op {
                Op::Scatter {
                    base,
                    depth,
                    address,
                    data,
                    enable,
                } => {
                    let addr = v(address);
                    if depth > 0 && known_mask[ids[address]] < depth as u64 {
                        writeln!(c, "if ({}) p[{base}+{addr}]={};", v(enable), v(data)).unwrap();
                    } else {
                        writeln!(
                            c,
                            "if ({} && {addr}<{depth}) p[{base}+{addr}]={};",
                            v(enable),
                            v(data)
                        )
                        .unwrap();
                    }
                    continue;
                }
                Op::Check(s, id) => {
                    writeln!(c, "if (!{} && f>{id}ULL) f={id}ULL;", v(s)).unwrap();
                    continue;
                }
                Op::Stop => continue,
                _ => unreachable!(),
            },
        };
        let id = inputs.len() + index + 1;
        known_mask[id] = out_mask;
        ids[op.dst().unwrap()] = id;
        #[cfg(any(feature = "aot-cone", feature = "aot-prefix"))]
        if let Some(plan) = &mut plan {
            plan.push(rhs);
            continue;
        }
        writeln!(c, "const U v{id}={rhs};").unwrap();
        for &slot in &early_stores[index] {
            writeln!(c, "p[{slot}]=v{id};").unwrap();
        }
    }
    #[cfg(any(feature = "aot-cone", feature = "aot-prefix"))]
    let _guards = plan.as_ref().map_or(0, |p| {
        p.write_helpers(c_out) + p.write(c, &early_stores)
    });
    #[cfg(any(feature = "aot-cone", feature = "aot-prefix"))]
    if let Some(slot) = out_plan {
        *slot = plan;
    }
    for (slot, &id) in ids.iter().enumerate() {
        if outputs[slot] != 0 && id > inputs.len() && !emitted_store[slot] {
            writeln!(c, "p[{slot}]=v{id};").unwrap();
        }
    }
    c.push_str("return f;\n}\n");
    #[cfg(feature = "aot-cone")]
    if emit_markers {
        writeln!(c, "/* aot-cone phase={name} guards={_guards} */").unwrap();
    }
    #[cfg(not(feature = "aot-cone"))]
    let _ = emit_markers;
    c_out.push_str(&fn_buf);
    memo_words
}
