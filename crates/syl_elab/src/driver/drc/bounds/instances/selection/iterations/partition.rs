//! Exact cut points for monotone natural-number comparisons.
use crate::{
    eir::{EirBinaryOp as Op, EirExpr},
    specialization::{Bindings, ParamValue, number},
};
use std::ops::Range;

#[cfg(test)]
mod tests;

/// Return the interior starts of intervals with constant `left.cmp(right)`.
/// The caller supplies the initial representative and the exclusive end.
pub(super) fn comparison_cuts(
    left: &EirExpr,
    right: &EirExpr,
    index: &str,
    bindings: &Bindings,
    range: Range<u64>,
) -> Option<Vec<u64>> {
    if range.is_empty() {
        return Some(Vec::new());
    }

    // Bound the expression walk before building fact keys. Two operands
    // changing in the same direction need not have a monotone comparison.
    const MAX_COMPARISON_NODES: usize = 64;
    let mut remaining = MAX_COMPARISON_NODES;
    let lhs = trend(left, index, &mut remaining)?;
    let rhs = trend(right, index, &mut remaining)?;
    lhs.combine(rhs.reverse())?;

    let left = left.fact_key();
    let right = right.fact_key();
    let mut scope = bindings.clone();
    scope.insert(index.to_owned(), ParamValue::Nat(range.start));
    let mut compare = |i| {
        *scope.get_mut(index)? = ParamValue::Nat(i);
        let a = number(&left, &scope).ok()?;
        let b = number(&right, &scope).ok()?;
        Some(a.cmp(&b))
    };

    // Every varying subexpression is monotone. Evaluating both closed
    // endpoints checks its extrema for overflow, underflow and division
    // by zero, even if an outer operation would hide its value.
    let last = range.end - 1;
    let mut start = range.start;
    let mut order = compare(start)?;
    let final_order = compare(last)?;
    let mut cuts = Vec::new();
    // Equality can occupy a plateau or be skipped entirely. In either
    // direction there are at most two transitions among <, = and >.
    for _ in 0..2 {
        if order == final_order {
            break;
        }
        let mut lo = start + 1;
        let mut hi = last;
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            if compare(mid)? == order {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        start = lo;
        order = compare(start)?;
        cuts.push(start);
    }
    (order == final_order).then_some(cuts)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Trend {
    Fixed,
    Increasing,
    Decreasing,
}

impl Trend {
    fn reverse(self) -> Self {
        match self {
            Self::Fixed => Self::Fixed,
            Self::Increasing => Self::Decreasing,
            Self::Decreasing => Self::Increasing,
        }
    }

    fn combine(self, other: Self) -> Option<Self> {
        match (self, other) {
            (Self::Fixed, t) | (t, Self::Fixed) => Some(t),
            (a, b) if a == b => Some(a),
            _ => None,
        }
    }
}

// Increasing and decreasing are non-strict. The sign of a product is
// known because static arithmetic operates on checked natural numbers.
fn trend(expr: &EirExpr, index: &str, remaining: &mut usize) -> Option<Trend> {
    use Trend::{Fixed, Increasing};
    *remaining = remaining.checked_sub(1)?;
    match expr {
        EirExpr::Int(_) | EirExpr::Bool(_) => Some(Fixed),
        // A textual dimension encoded as an identifier may itself contain
        // the index. Only atoms are safe to classify by name.
        EirExpr::Ident(name) if name.chars().all(|c| c == '_' || c.is_alphanumeric()) => {
            Some(if name == index { Increasing } else { Fixed })
        }
        EirExpr::Binary { op, left, right } => {
            let a = trend(left, index, remaining)?;
            let b = trend(right, index, remaining)?;
            match op {
                Op::Add | Op::Mul => a.combine(b),
                Op::Sub | Op::Div => a.combine(b.reverse()),
                _ if a == Fixed && b == Fixed => Some(Fixed),
                _ => None,
            }
        }
        EirExpr::Unary { expr, .. } if trend(expr, index, remaining)? == Fixed => Some(Fixed),
        EirExpr::Call { name, args } if name == "$clog2" && args.len() == 1 => {
            trend(&args[0], index, remaining)
        }
        // Natural subtraction lowers to max(a,b) - b. Recognize only
        // the exact min/max spelling, never a general conditional.
        EirExpr::Mux {
            cond,
            then_value,
            else_value,
        } => {
            let EirExpr::Binary {
                op: Op::Lt | Op::Gt,
                left,
                right,
            } = cond.as_ref()
            else {
                return None;
            };
            let before = *remaining;
            let a = trend(then_value, index, remaining)?;
            let b = trend(else_value, index, remaining)?;
            // The condition contains another copy of both operands.
            let copies = before - *remaining;
            *remaining = remaining.checked_sub(1 + copies)?;
            if left != then_value || right != else_value {
                return None;
            }
            a.combine(b)
        }
        _ => None,
    }
}
