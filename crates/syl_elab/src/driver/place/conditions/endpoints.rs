//! Compare static terms at an endpoint of a nonempty generate loop.
//! Only relative order matters, so the last iteration needs no numeric N.
use super::{StaticChoice, StaticTest};
use crate::eir::{EirBinaryOp as Op, EirExpr};

#[derive(Clone, Copy)]
pub(crate) enum LoopEndpoint<'a> {
    First,
    Last { end: &'a str },
}

#[derive(PartialEq, Eq)]
pub(crate) struct StaticComparison {
    op: Op,
    left: Term,
    right: Term,
}

#[derive(PartialEq, Eq)]
enum Term {
    Literal(u64),
    Name(String),
    Successor(String),
    Predecessor(String),
}

impl Term {
    fn parse(expr: &EirExpr) -> Option<Self> {
        use EirExpr::{Binary, Ident, Int};
        match expr {
            Int(value) => Some(Self::Literal(*value)),
            Ident(name) => Some(Self::Name(name.clone())),
            Binary { op, left, right } => match (op, left.as_ref(), right.as_ref()) {
                (Op::Add, Ident(name), Int(1)) | (Op::Add, Int(1), Ident(name)) => {
                    Some(Self::Successor(name.clone()))
                }
                (Op::Sub, Ident(name), Int(1)) => Some(Self::Predecessor(name.clone())),
                _ => None,
            },
            _ => None,
        }
    }

    fn references(&self, index: &str) -> bool {
        match self {
            Self::Literal(_) => false,
            Self::Name(name) | Self::Successor(name) | Self::Predecessor(name) => name == index,
        }
    }

    fn relative_to(&self, index: &str, point: LoopEndpoint<'_>) -> Option<u64> {
        // At i = 0 use the literal values. At i = N - 1 subtract N - 1
        // from both operands. The loop is active, so N >= 1 and i + 1
        // cannot overflow. Do not cancel arbitrary natural subtractions.
        match (self, point) {
            (Self::Literal(n), LoopEndpoint::First) => Some(*n),
            (Self::Name(i), _) if i == index => Some(0),
            (Self::Successor(i), _) if i == index => Some(1),
            (Self::Name(n), LoopEndpoint::Last { end }) if n == end => Some(1),
            (Self::Predecessor(n), LoopEndpoint::Last { end }) if n == end => Some(0),
            _ => None,
        }
    }
}

impl StaticComparison {
    pub(super) fn parse(op: Op, left: &EirExpr, right: &EirExpr) -> Option<Self> {
        if !matches!(
            op,
            Op::Eq | Op::NotEq | Op::Lt | Op::LtEq | Op::Gt | Op::GtEq
        ) {
            return None;
        }
        Some(Self {
            op,
            left: Term::parse(left)?,
            right: Term::parse(right)?,
        })
    }

    pub(super) fn references(&self, index: &str) -> bool {
        self.left.references(index) || self.right.references(index)
    }

    fn at(&self, index: &str, point: LoopEndpoint<'_>) -> Option<bool> {
        let left = self.left.relative_to(index, point)?;
        let right = self.right.relative_to(index, point)?;
        Some(match self.op {
            Op::Eq => left == right,
            Op::NotEq => left != right,
            Op::Lt => left < right,
            Op::LtEq => left <= right,
            Op::Gt => left > right,
            Op::GtEq => left >= right,
            _ => return None,
        })
    }
}

impl StaticChoice {
    pub(crate) fn at_loop_endpoint(&self, index: &str, point: LoopEndpoint<'_>) -> Option<bool> {
        let value = match (&self.test, point) {
            (StaticTest::Equals(i, n), LoopEndpoint::First) if i == index => *n == 0,
            (StaticTest::Before(i, bound), LoopEndpoint::First) if i == index => *bound != 0,
            (StaticTest::Comparison(comparison), _) => comparison.at(index, point)?,
            _ => return None,
        };
        Some(value == self.positive)
    }
}

#[cfg(test)]
mod tests;
