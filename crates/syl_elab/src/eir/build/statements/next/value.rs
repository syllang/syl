//! Combinational next value. No target lookup, scope or driver mutation.
use crate::eir::EirExpr;
use syl_span::Span;

pub(in super::super) struct Update {
    pub(in super::super) value: EirExpr,
    pub(in super::super) reads: Vec<EirExpr>,
    pub(in super::super) span: Span,
}

impl Update {
    /// Missing branches read the old value. Preserve both branches' read
    /// dependencies even when the mux can be folded away.
    pub(super) fn select(
        cond: &EirExpr,
        old: EirExpr,
        yes: Option<Self>,
        no: Option<Self>,
        span: Span,
    ) -> Self {
        let hold = || Self {
            value: old.clone(),
            reads: Vec::new(),
            span,
        };
        let mut lhs = yes.unwrap_or_else(hold);
        let rhs = no.unwrap_or_else(hold);
        if lhs.reads != rhs.reads {
            lhs.reads.extend(rhs.reads);
        }
        Self {
            value: if lhs.value == rhs.value {
                lhs.value
            } else {
                EirExpr::mux(cond.clone(), lhs.value, rhs.value)
            },
            reads: lhs.reads,
            span,
        }
    }
}
