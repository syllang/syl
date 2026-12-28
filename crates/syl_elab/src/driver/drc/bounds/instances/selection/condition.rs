use crate::{
    eir::{EirBinaryOp, EirExpr, EirUnaryOp},
    specialization::{Bindings, number},
};

// A single decisive operand is sufficient even when a required
// parameter in the other operand has no binding yet.
pub(super) fn condition(expr: &EirExpr, bindings: &Bindings) -> Option<bool> {
    match expr {
        EirExpr::Unary {
            op: EirUnaryOp::Not,
            expr,
        } => Some(!condition(expr, bindings)?),
        EirExpr::Binary {
            op: op @ (EirBinaryOp::AndAnd | EirBinaryOp::OrOr),
            left,
            right,
        } => {
            let decisive = *op == EirBinaryOp::OrOr;
            let lhs = condition(left, bindings);
            if lhs == Some(decisive) {
                return lhs;
            }
            let rhs = condition(right, bindings);
            if rhs == Some(decisive) {
                rhs
            } else {
                lhs.and(rhs)
            }
        }
        _ => number(&expr.fact_key(), bindings).ok().map(|n| n != 0),
    }
}
