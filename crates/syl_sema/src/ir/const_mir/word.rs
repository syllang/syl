//! The host representation is private. Elaboration exchanges canonical
//! two's-complement bits with Const MIR and never depends on bigint internals.
use super::{ConstExpr, ConstExprKind, ConstValue};
use crate::{CompileError, ConstEvalError};
use num_bigint::{BigInt, Sign};
use std::sync::Arc;
use syl_hir::MirPattern;
use syl_span::Span;

// One materialized word can hold as many bits as a single VCD signal.
// This bound does not apply to symbolic or runtime hardware widths.
pub(crate) const MAX_WORD_BITS: u64 = 1 << 20;

pub(crate) fn check_word_width(width: u64, span: Span) -> Result<(), CompileError> {
    if width == 0 {
        return Err(CompileError::lowering_at(
            ConstEvalError::InvalidElaborationExpression,
            span,
        ));
    }
    if width > MAX_WORD_BITS {
        return Err(CompileError::lowering_at(
            ConstEvalError::WordLimitExceeded {
                resource: "bits in one constant",
                required: width,
                limit: MAX_WORD_BITS,
            },
            span,
        ));
    }
    Ok(())
}

/// A wide hardware scalar with a fixed width and signedness.
/// Clones share the packed data. Equality includes width and signedness.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub struct ConstWord {
    width: u64,
    signed: bool,
    limbs: Arc<[u64]>,
}

impl ConstWord {
    /// Declared number of bits, independent of the value's magnitude.
    pub fn width(&self) -> u64 {
        self.width
    }

    /// Whether the most significant bit represents a negative weight.
    pub fn is_signed(&self) -> bool {
        self.signed
    }

    /// Little-endian 64-bit limbs. Unused bits in the final limb are zero.
    pub fn limbs(&self) -> &[u64] {
        &self.limbs
    }

    /// Whether all declared bits are zero.
    pub fn is_zero(&self) -> bool {
        self.limbs.iter().all(|&n| n == 0)
    }

    /// Read packed bits without truncation, for consumers such as memory images.
    pub fn to_u128(&self) -> Option<u128> {
        self.limbs[2..]
            .iter()
            .all(|&n| n == 0)
            .then(|| u128::from(self.limbs[0]) | (u128::from(self.limbs[1]) << 64))
    }

    /// Returns no decision for patterns outside the integer domain.
    pub fn matches_pattern(&self, pattern: &MirPattern) -> Option<bool> {
        match pattern {
            MirPattern::Int(n, _) => {
                Some(self.limbs[0] == *n && self.limbs[1..].iter().all(|&n| n == 0))
            }
            MirPattern::NegativeInt(0, _) if self.signed => Some(self.is_zero()),
            MirPattern::NegativeInt(n, _) if self.signed => {
                // A pattern magnitude fits one limb. All higher bits of
                // a negative pattern are sign bits, including partial limbs.
                let last = self.limbs.len() - 1;
                let top = u64::MAX >> (63 - ((self.width - 1) % 64));
                Some(
                    self.limbs[0] == n.wrapping_neg()
                        && self.limbs[last] == top
                        && self.limbs[1..last].iter().all(|&n| n == u64::MAX),
                )
            }
            MirPattern::Wildcard(_) => Some(true),
            _ => None,
        }
    }

    pub(super) fn reinterpret(mut self, signed: bool) -> Self {
        self.signed = signed;
        self
    }

    pub(super) fn integer(&self, signed: bool) -> BigInt {
        let digits = self
            .limbs
            .iter()
            .flat_map(|&limb| [limb as u32, (limb >> 32) as u32])
            .collect::<Vec<_>>();
        let value = BigInt::new(Sign::Plus, digits);
        if signed && value.bits() == self.width {
            value - (BigInt::from(1u8) << self.width)
        } else {
            value
        }
    }

    pub(super) fn encode(
        width: u64,
        signed: bool,
        value: BigInt,
        span: Span,
    ) -> Result<ConstValue, CompileError> {
        check_word_width(width, span)?;
        let bits = if value.sign() == Sign::Minus || value.bits() > width {
            value & ((BigInt::from(1u8) << width) - 1u8)
        } else {
            value
        };
        if width <= 64 {
            return Ok(ConstValue::Nat(
                bits.magnitude().iter_u64_digits().next().unwrap_or(0),
            ));
        }
        let mut limbs = bits.magnitude().to_u64_digits();
        limbs.resize(width.div_ceil(64) as usize, 0);
        Ok(ConstValue::Word(Self {
            width,
            signed,
            limbs: limbs.into(),
        }))
    }
}

/// A scalar hardware conversion. The result width is stored on the expression.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ConstConversion {
    Unsigned,
    Signed,
    Resize,
    SignExtend,
    ZeroExtend,
    Truncate,
}

impl ConstExpr {
    /// Preserve a positive source literal until its natural or hardware use is known.
    pub fn integer(value: u128, span: Span) -> Self {
        match u64::try_from(value) {
            Ok(n) => Self::nat(n, span),
            Err(_) => Self::new(ConstExprKind::Integer(value), span),
        }
    }

    /// Preserve the layout of a previously evaluated wide operand.
    pub fn word(value: ConstWord, span: Span) -> Self {
        Self::new(ConstExprKind::Word(value), span)
    }

    /// Lower a resolved bit-vector builtin. Reinterpretations take no width.
    pub fn conversion(name: &str, width: Option<u64>, value: Self, span: Span) -> Option<Self> {
        use ConstConversion::*;
        let op = match (name, width) {
            ("UInt" | "Bits", Some(_)) | ("as_uint" | "as_bits" | "pack", None) => Unsigned,
            ("SInt", Some(_)) | ("as_sint", None) => Signed,
            ("resize", Some(_)) => Resize,
            ("sext", Some(_)) => SignExtend,
            ("zext", Some(_)) => ZeroExtend,
            ("truncate", Some(_)) => Truncate,
            _ => return None,
        };
        Some(Self::new(
            ConstExprKind::Conversion {
                op,
                width,
                value: Box::new(value),
            },
            span,
        ))
    }
}
