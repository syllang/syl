use super::{ConstEvalEnv, ConstEvaluator};
use crate::{
    CompileError, ConstEvalError,
    ir::const_mir::{ConstConversion, ConstExpr, ConstKind, ConstValue, ConstWord},
    tir::ScalarDomain,
};
use num_bigint::BigInt;
use syl_span::Span;

impl ConstConversion {
    pub(super) fn domain(self, width: Option<u64>, input: Option<ScalarDomain>) -> ScalarDomain {
        let (source, source_signed) = match input {
            Some(ScalarDomain::Word { width, signed }) => (width, signed),
            _ => (None, false),
        };
        ScalarDomain::Word {
            width: width.or(source),
            signed: match self {
                Self::Signed => true,
                Self::Unsigned => false,
                _ => source_signed,
            },
        }
    }
}

impl ConstEvaluator<'_> {
    pub(super) fn convert_word(
        &mut self,
        (op, width): (ConstConversion, Option<u64>),
        source: &ConstExpr,
        span: Span,
        env: &mut ConstEvalEnv,
    ) -> Result<ConstValue, CompileError> {
        let input = self.comparison_domain(source);
        let ScalarDomain::Word {
            width: Some(target),
            signed,
        } = op.domain(width, input)
        else {
            return Ok(ConstValue::Unknown(ConstKind::Nat));
        };
        self.word_budget.materialize(target, span)?;
        let extend = |is_signed| match op {
            ConstConversion::SignExtend => true,
            ConstConversion::ZeroExtend | ConstConversion::Unsigned => false,
            _ => is_signed,
        };
        let expected = Some(ScalarDomain::Word {
            width: Some(target),
            signed,
        });
        let narrow = |bits| ConstValue::Nat(bits & (u64::MAX >> (64 - target)));
        let number = match self.mir_expr_value_in(source, env, input.or(expected))? {
            ConstValue::Word(word) if word.width() == target => {
                return Ok(ConstValue::Word(word.reinterpret(signed)));
            }
            ConstValue::Word(word) if target <= 64 => {
                return Ok(narrow(word.limbs()[0]));
            }
            ConstValue::Word(word) => word.integer(extend(word.is_signed())),
            ConstValue::Nat(bits) => {
                // Decode a narrow source using one extra sign bit. No bigint
                // arithmetic is needed unless the destination is wider.
                let mut n = i128::from(bits);
                if let Some(ScalarDomain::Word {
                    width: Some(w @ 1..=64),
                    signed,
                }) = input
                    && extend(signed)
                    && bits >> (w - 1) & 1 == 1
                {
                    n -= 1_i128 << w;
                }
                if target <= 64 {
                    return Ok(narrow(n as u64));
                }
                BigInt::from(n)
            }
            ConstValue::Unknown(ConstKind::Nat) => {
                return Ok(ConstValue::Unknown(ConstKind::Nat));
            }
            _ => return Err(self.const_error(ConstEvalError::InvalidElaborationExpression, span)),
        };
        ConstWord::encode(target, signed, number, span)
    }
}
