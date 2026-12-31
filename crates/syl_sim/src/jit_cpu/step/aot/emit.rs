//! Match jit_cpu/lower.rs. Only emit static identifiers and decimal numbers.
//! Inputs are snapshotted before any RAM operation. Non-RAM stores occur last.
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

fn binary(op: B, x: &str, y: &str, signed: bool) -> String {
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

pub(super) fn phase(
    c: &mut String,
    name: &str,
    ops: &[Op],
    inputs: &[u64],
    outputs: &[u64],
) -> usize {
    writeln!(c, "U {name}(U *p) {{\nU f=UINT64_MAX;\nconst U v0=0;").unwrap();
    let mut ids = vec![0; inputs.len()];
    for (slot, &live) in inputs.iter().enumerate() {
        if live != 0 {
            ids[slot] = slot + 1;
            writeln!(c, "const U v{}=p[{slot}];", slot + 1).unwrap();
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
    for (index, &op) in ops.iter().enumerate() {
        let v = |slot: usize| format!("v{}", ids[slot]);
        let rhs = match op {
            Op::Const(_, n) => format!("{n}ULL"),
            Op::Copy(_, s) => v(s),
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
                if merge {
                    write!(bits, " | ({} & {}ULL)", v(dst), !mask).unwrap();
                }
                bits
            }
            Op::Binary { a, b, op, mask, .. } => {
                format!("({}) & {mask}ULL", binary(op, &v(a), &v(b), false))
            }
            Op::SignedBinary {
                a, b, op, width, ..
            } => {
                assert!((1..=64).contains(&width));
                let n = 64 - width;
                let extend = |s| format!("extend({},{n})", v(s));
                let y = if op == B::AShr { v(b) } else { extend(b) };
                format!(
                    "(U)({}) & {}ULL",
                    binary(op, &extend(a), &y, true),
                    u64::MAX >> n
                )
            }
            Op::MulHigh { a, b, .. } => format!("((__uint128_t){} * {}) >> 64", v(a), v(b)),
            Op::Mux { cond, a, b, .. } => format!("{} ? {} : {}", v(cond), v(a), v(b)),
            Op::Lookup { a, b, table, .. } => {
                let bits = table.a_bits;
                let key = format!(
                    "((({} & {}ULL) | ({} << {bits})) & {}ULL)",
                    v(a),
                    (1u64 << bits) - 1,
                    v(b),
                    table.input_mask
                );
                format!(
                    "({}ULL >> ({key} << {})) & {}ULL",
                    table.values, table.stride, table.output_mask
                )
            }
            Op::Gather {
                base,
                depth,
                address,
                ..
            } => {
                let addr = v(address);
                format!("{addr}<{depth} ? p[{base}+{addr}] : 0")
            }
            Op::Scatter {
                base,
                depth,
                address,
                data,
                enable,
            } => {
                let addr = v(address);
                writeln!(
                    c,
                    "if ({} && {addr}<{depth}) p[{base}+{addr}]={};",
                    v(enable),
                    v(data)
                )
                .unwrap();
                continue;
            }
            Op::Check(s, id) => {
                writeln!(c, "if (!{} && f>{id}ULL) f={id}ULL;", v(s)).unwrap();
                continue;
            }
            Op::Stop => continue,
        };
        let id = inputs.len() + index + 1;
        ids[op.dst().unwrap()] = id;
        #[cfg(any(feature = "aot-cone", feature = "aot-prefix"))]
        if let Some(plan) = &mut plan {
            plan.push(rhs);
            continue;
        }
        writeln!(c, "const U v{id}={rhs};").unwrap();
    }
    #[cfg(any(feature = "aot-cone", feature = "aot-prefix"))]
    let _guards = plan.map_or(0, |p| p.write(c));
    for (slot, &id) in ids.iter().enumerate() {
        if outputs[slot] != 0 && id > inputs.len() {
            writeln!(c, "p[{slot}]=v{id};").unwrap();
        }
    }
    c.push_str("return f;\n}\n");
    #[cfg(feature = "aot-cone")]
    writeln!(c, "/* aot-cone phase={name} guards={_guards} */").unwrap();
    memo_words
}
