use super::{ConstEvalEnv, ConstEvaluator};
use crate::{
    CompileError, ConstEvalError,
    ir::const_mir::{
        ConstConversion, ConstExpr, ConstExprKind, ConstKind, ConstValue, ConstWord,
        word::check_word_width,
    },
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
        let input = self.domain(source);
        let ScalarDomain::Word {
            width: Some(target),
            signed,
        } = op.domain(width, input)
        else {
            return Ok(ConstValue::Unknown(ConstKind::Nat));
        };
        check_word_width(target, span)?;
        let extend = |is_signed| match op {
            ConstConversion::SignExtend => true,
            ConstConversion::ZeroExtend | ConstConversion::Unsigned => false,
            _ => is_signed,
        };
        let number = if let ConstExprKind::Integer(n) = source.kind() {
            self.consume_step(source.span())?;
            BigInt::from(*n)
        } else {
            let expected = Some(ScalarDomain::Word {
                width: Some(target),
                signed,
            });
            match self.mir_expr_value_in(source, env, expected)? {
                ConstValue::Word(word) => word.integer(extend(word.is_signed())),
                ConstValue::Nat(bits) => {
                    if let Some(ScalarDomain::Word {
                        width: Some(w @ 1..=64),
                        signed,
                    }) = input
                        && extend(signed)
                        && bits >> (w - 1) & 1 == 1
                    {
                        BigInt::from(bits) - (BigInt::from(1u8) << w)
                    } else {
                        BigInt::from(bits)
                    }
                }
                ConstValue::Unknown(ConstKind::Nat) => {
                    return Ok(ConstValue::Unknown(ConstKind::Nat));
                }
                _ => {
                    return Err(
                        self.const_error(ConstEvalError::InvalidElaborationExpression, span)
                    );
                }
            }
        };
        ConstWord::encode(target, signed, number, span)
    }
}
