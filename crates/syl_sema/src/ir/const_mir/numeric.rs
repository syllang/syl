//! Arithmetic shared by TIR literal checks and Const MIR. Unannotated
//! expressions retain precision until a declaration checks the range. Once an
//! operand has a hardware type the evaluator normalizes after every operation.
use super::{checked_integer_binary, word::check_word_width};
use crate::{CompileError, ConstEvalError};
use num_bigint::{BigInt, Sign};
use std::cmp::Ordering;
use syl_hir::MirBinaryOp as B;
use syl_span::Span;

pub(crate) enum Integer {
    Inline(i128),
    Wide(BigInt),
}

impl Integer {
    pub(crate) fn literal(n: u128, wide: bool) -> Self {
        if !wide && let Ok(n) = i128::try_from(n) {
            Self::Inline(n)
        } else {
            Self::Wide(BigInt::from(n))
        }
    }

    pub(crate) fn into_big(self) -> BigInt {
        match self {
            Self::Inline(n) => BigInt::from(n),
            Self::Wide(n) => n,
        }
    }

    pub(super) fn compare(self, rhs: Self) -> Ordering {
        match (self, rhs) {
            (Self::Inline(a), Self::Inline(b)) => a.cmp(&b),
            (a, b) => a.into_big().cmp(&b.into_big()),
        }
    }

    pub(crate) fn negate(self, span: Span) -> Result<Self, CompileError> {
        match self {
            Self::Inline(n) => n
                .checked_neg()
                .map(Self::Inline)
                .ok_or_else(|| invalid(span)),
            Self::Wide(n) => Ok(Self::Wide(-n)),
        }
    }

    pub(super) fn invert(self) -> Self {
        match self {
            Self::Inline(n) => Self::Inline(!n),
            Self::Wide(n) => Self::Wide(!n),
        }
    }
}

fn invalid(span: Span) -> CompileError {
    CompileError::lowering_at(ConstEvalError::InvalidConstBinaryExpression, span)
}

// Per root expression, in addition to STEP_LIMIT. Multiplication and long
// division are conservatively charged by the product of significant lengths.
// Bound the work *before* the operation, including shifts with huge counts.
const MAX_LIMB_WORK: u64 = 1 << 22;

#[derive(Default)]
pub(crate) struct WordBudget {
    used: u64,
}

impl WordBudget {
    fn charge(&mut self, work: u64, span: Span) -> Result<(), CompileError> {
        self.used = self.used.saturating_add(work);
        if self.used > MAX_LIMB_WORK {
            return Err(CompileError::lowering_at(
                ConstEvalError::WordLimitExceeded {
                    resource: "64-bit limb operations per expression",
                    required: self.used,
                    limit: MAX_LIMB_WORK,
                },
                span,
            ));
        }
        Ok(())
    }

    pub(super) fn materialize(&mut self, width: u64, span: Span) -> Result<(), CompileError> {
        check_word_width(width, span)?;
        if width > 64 {
            self.charge(width.div_ceil(64), span)?;
        }
        Ok(())
    }

    pub(crate) fn binary(
        &mut self,
        op: B,
        numbers: (Integer, Integer),
        typed_width: Option<u64>,
        span: Span,
    ) -> Result<Option<Integer>, CompileError> {
        use Integer::*;
        let (a, b) = match numbers {
            (Inline(a), Inline(b)) if typed_width.is_none_or(|w| w <= 64) => {
                let n = match (op, typed_width) {
                    (B::Mul, Some(_)) => a.wrapping_mul(b),
                    (B::Shl, Some(w)) if b >= 0 => {
                        if b >= i128::from(w) {
                            0
                        } else {
                            a << b
                        }
                    }
                    (B::Shr, Some(w)) if b >= 0 => {
                        i128::from((a as u64) & (u64::MAX >> (64 - w))) >> b.min(64)
                    }
                    _ => return Ok(checked_integer_binary(op, a, b, span)?.map(Inline)),
                };
                return Ok(Some(Inline(n)));
            }
            (a, b) => (a.into_big(), b.into_big()),
        };
        let lhs = a.bits().div_ceil(64).max(1);
        let rhs = b.bits().div_ceil(64).max(1);
        self.charge(
            match op {
                B::Mul | B::Div | B::Rem => lhs.saturating_mul(rhs),
                _ => lhs.max(rhs),
            },
            span,
        )?;
        let value = match op {
            B::Add => a + b,
            B::Sub => a - b,
            B::Mul => a * b,
            B::Div | B::Rem if b.sign() == Sign::NoSign => return Err(invalid(span)),
            B::Div => a / b,
            B::Rem => a % b,
            B::BitAnd => a & b,
            B::BitOr => a | b,
            B::BitXor => a ^ b,
            B::Shl | B::Shr | B::AShr => {
                if b.sign() == Sign::Minus {
                    return Err(invalid(span));
                }
                let shift = u64::try_from(&b).unwrap_or(u64::MAX);
                match op {
                    B::Shl
                        if a.sign() == Sign::NoSign
                            || typed_width.is_some_and(|width| shift >= width) =>
                    {
                        BigInt::from(0)
                    }
                    B::Shl => {
                        let bits = a.bits().saturating_add(shift);
                        // A typed shift may need a transient high half, but its
                        // count is already bounded by the target width.
                        self.materialize(typed_width.unwrap_or(bits), span)?;
                        a << shift
                    }
                    B::Shr if typed_width.is_some() => {
                        let width = typed_width.unwrap();
                        let raw = a & ((BigInt::from(1u8) << width) - 1u8);
                        raw >> shift.min(width)
                    }
                    _ => {
                        let count = shift.min(a.bits());
                        a >> count
                    }
                }
            }
            _ => return Ok(None),
        };
        if typed_width.is_none() && value.bits() > 0 {
            check_word_width(value.bits(), span)?;
        }
        Ok(Some(Wide(value)))
    }
}
