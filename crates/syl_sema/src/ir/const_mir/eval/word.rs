//! Declaration domains, typed wrapping and hardware comparisons.
use super::{ConstEvalEnv, ConstEvaluator};
use crate::{
    CompileError, ConstEvalError,
    ir::const_mir::{ConstExpr, ConstExprKind, ConstKind, ConstValue, ConstWord, Integer},
    tir::ScalarDomain,
};
use num_bigint::BigInt;
use syl_hir::{MirBinaryOp as B, MirUnaryOp as U};
use syl_span::Span;

#[derive(Clone, Copy)]
struct Word {
    width: u64,
    signed: bool,
}

impl Word {
    fn encode(self, value: Integer, span: Span) -> Result<ConstValue, CompileError> {
        match value {
            Integer::Inline(n) if self.width <= 64 => Ok(ConstValue::Nat(self.mask(n))),
            n => ConstWord::encode(self.width, self.signed, n.into_big(), span),
        }
    }

    fn mask(self, value: i128) -> u64 {
        (value as u64) & (u64::MAX >> (64 - self.width))
    }

    fn normalize(self, value: Integer) -> Integer {
        if let Integer::Inline(n) = value
            && self.width <= 64
        {
            return Integer::Inline(self.decode(self.mask(n)));
        }
        let modulus = BigInt::from(1u8) << self.width;
        let bits = value.into_big() & (&modulus - 1u8);
        Integer::Wide(if self.signed && bits.bits() == self.width {
            bits - modulus
        } else {
            bits
        })
    }

    fn decode(self, bits: u64) -> i128 {
        let n = i128::from(bits);
        if self.signed && self.width <= 64 && bits >> (self.width - 1) != 0 {
            n - (1_i128 << self.width)
        } else {
            n
        }
    }
}

fn arithmetic(expr: &ConstExpr) -> bool {
    matches!(
        expr.kind(),
        ConstExprKind::Unary {
            op: U::Neg | U::NotWord,
            ..
        } | ConstExprKind::Binary {
            op: B::Add
                | B::Sub
                | B::Mul
                | B::Div
                | B::Rem
                | B::BitAnd
                | B::BitOr
                | B::BitXor
                | B::Shl
                | B::Shr
                | B::AShr,
            ..
        }
    )
}

impl ConstEvaluator<'_> {
    pub(super) fn domain(&self, expr: &ConstExpr) -> Option<ScalarDomain> {
        match expr.kind() {
            ConstExprKind::Word(word) => {
                return Some(ScalarDomain::Word {
                    width: Some(word.width()),
                    signed: word.is_signed(),
                });
            }
            ConstExprKind::Conversion { op, width, value } => {
                return Some(op.domain(*width, self.comparison_domain(value)));
            }
            _ => {}
        }
        let widths = self.program_layout?.widths.as_ref()?;
        if let ConstExprKind::Call { callee, .. } = expr.kind() {
            return widths.result_domain(*callee);
        }
        widths.expression_domain(expr.origin()?)
    }

    // A natural alias may be assigned a hardware type. The initializer
    // still saturates, but subsequent operations consume the assigned word.
    fn output_domain(&self, expr: &ConstExpr) -> Option<ScalarDomain> {
        match self.domain(expr) {
            Some(ScalarDomain::Natural) => self
                .program_layout?
                .widths
                .as_ref()?
                .assigned_domain(expr.origin()?)
                .or(Some(ScalarDomain::Natural)),
            other => other,
        }
    }

    // A comparison can have two unnamed operands (e.g. S + 1 < 0). Find
    // the hardware type without looking through a natural declaration.
    pub(super) fn comparison_domain(&self, expr: &ConstExpr) -> Option<ScalarDomain> {
        if let Some(domain) = self.output_domain(expr) {
            return matches!(domain, ScalarDomain::Word { .. }).then_some(domain);
        }
        if !arithmetic(expr) {
            return None;
        }
        match expr.kind() {
            ConstExprKind::Unary { expr, .. } => self.comparison_domain(expr),
            ConstExprKind::Binary { left, right, .. } => self
                .comparison_domain(left)
                .or_else(|| self.comparison_domain(right)),
            _ => None,
        }
    }

    // A natural initializer still runs in its own domain. Convert the final
    // nonnegative result only after the natural operation (e.g. 1 - 3).
    pub(super) fn materialize_word(
        &mut self,
        value: ConstValue,
        expr: &ConstExpr,
        expected: Option<ScalarDomain>,
    ) -> Result<ConstValue, CompileError> {
        if let ConstValue::Nat(bits) = value
            && let Some(ScalarDomain::Word {
                width: Some(width @ 65..),
                signed,
            }) = self
                .output_domain(expr)
                .filter(|domain| matches!(domain, ScalarDomain::Word { .. }))
                .or(expected)
        {
            self.word_budget.materialize(width, expr.span())?;
            return ConstWord::encode(width, signed, BigInt::from(bits), expr.span());
        }
        Ok(value)
    }

    pub(super) fn word_value(
        &mut self,
        expr: &ConstExpr,
        env: &mut ConstEvalEnv,
        expected: Option<ScalarDomain>,
    ) -> Result<Option<ConstValue>, CompileError> {
        if let ConstExprKind::Binary { op, left, right } = expr.kind()
            && matches!(op, B::Eq | B::NotEq | B::Lt | B::LtEq | B::Gt | B::GtEq)
        {
            let Some(ScalarDomain::Word { width, signed }) = self
                .comparison_domain(left)
                .or_else(|| self.comparison_domain(right))
            else {
                return Ok(None);
            };
            let Some(width @ 1..) = width else {
                return Ok(Some(ConstValue::Unknown(ConstKind::Bool)));
            };
            self.word_budget.materialize(width, expr.span())?;
            let word = Word { width, signed };
            let (Some((a, _)), Some((b, _))) = (
                self.operand(left, env, word)?,
                self.operand(right, env, word)?,
            ) else {
                return Ok(Some(ConstValue::Unknown(ConstKind::Bool)));
            };
            let cmp = a.compare(b);
            return Ok(Some(ConstValue::Bool(match op {
                B::Eq => cmp.is_eq(),
                B::NotEq => !cmp.is_eq(),
                B::Lt => cmp.is_lt(),
                B::LtEq => cmp.is_le(),
                B::Gt => cmp.is_gt(),
                B::GtEq => cmp.is_ge(),
                _ => unreachable!(),
            })));
        }
        if !arithmetic(expr) && !matches!(expr.kind(), ConstExprKind::Integer(_)) {
            return Ok(None);
        }
        let Some(ScalarDomain::Word { width, signed }) = self.domain(expr).or(expected) else {
            return Ok(None);
        };
        let Some(width @ 1..) = width else {
            return Ok(Some(ConstValue::Unknown(ConstKind::Nat)));
        };
        self.word_budget.materialize(width, expr.span())?;
        let word = Word { width, signed };
        if let ConstExprKind::Integer(n) = expr.kind() {
            return word
                .encode(Integer::literal(*n, true), expr.span())
                .map(Some);
        }
        let result = self.integer_operation(expr, env, word)?;
        Ok(Some(match result {
            Some((value, _)) => word.encode(value, expr.span())?,
            None => ConstValue::Unknown(ConstKind::Nat),
        }))
    }

    // An untyped subtree keeps checked integer precision. Once an operand
    // has a hardware type its operation wraps at that width before reuse.
    fn operand(
        &mut self,
        expr: &ConstExpr,
        env: &mut ConstEvalEnv,
        word: Word,
    ) -> Result<Option<(Integer, bool)>, CompileError> {
        let domain = self.output_domain(expr);
        if domain.is_none() && arithmetic(expr) {
            self.consume_step(expr.span())?;
            return self.integer_operation(expr, env, word);
        }
        if let ConstExprKind::Integer(n) = expr.kind()
            && domain.is_none()
        {
            self.consume_step(expr.span())?;
            return Ok(Some((Integer::literal(*n, true), false)));
        }
        match self.mir_expr_value(expr, env)? {
            ConstValue::Word(n) => {
                self.word_budget.materialize(n.width(), expr.span())?;
                Ok(Some((Integer::Wide(n.integer(n.is_signed())), true)))
            }
            ConstValue::Nat(bits) => match domain {
                Some(ScalarDomain::Word {
                    width: Some(width @ 1..),
                    signed,
                }) => Ok(Some((
                    Integer::Inline(Word { width, signed }.decode(bits)),
                    true,
                ))),
                Some(ScalarDomain::Word { .. }) => Ok(None),
                _ => Ok(Some((
                    Integer::literal(bits.into(), word.width > 64),
                    false,
                ))),
            },
            ConstValue::Unknown(ConstKind::Nat) => Ok(None),
            _ => Err(self.const_error(ConstEvalError::InvalidConstBinaryExpression, expr.span())),
        }
    }

    fn integer_operation(
        &mut self,
        expr: &ConstExpr,
        env: &mut ConstEvalEnv,
        word: Word,
    ) -> Result<Option<(Integer, bool)>, CompileError> {
        let invalid =
            || CompileError::lowering_at(ConstEvalError::InvalidConstBinaryExpression, expr.span());
        let (value, typed) = match expr.kind() {
            ConstExprKind::Unary { op, expr: value } => {
                let Some((n, typed)) = self.operand(value, env, word)? else {
                    return Ok(None);
                };
                (
                    if *op == U::Neg {
                        n.negate(expr.span())?
                    } else {
                        n.invert()
                    },
                    typed,
                )
            }
            ConstExprKind::Binary { op, left, right } => {
                let (Some((a, a_typed)), Some((b, b_typed))) = (
                    self.operand(left, env, word)?,
                    self.operand(right, env, word)?,
                ) else {
                    return Ok(None);
                };
                let typed = a_typed || b_typed;
                // >> follows the input's signedness. >>> always fills from
                // its top bit, even when the result remains unsigned.
                let (op, a) = match *op {
                    B::Shr if typed && word.signed => (B::AShr, a),
                    B::AShr if typed && !word.signed => (
                        B::AShr,
                        Word {
                            signed: true,
                            ..word
                        }
                        .normalize(a),
                    ),
                    op => (op, a),
                };
                let value = self
                    .word_budget
                    .binary(op, (a, b), typed.then_some(word.width), expr.span())?
                    .ok_or_else(invalid)?;
                (value, typed)
            }
            _ => unreachable!("only integer operations enter this path"),
        };
        let value = if typed {
            // Even a small mathematical result can require a full-width mask.
            self.word_budget.materialize(word.width, expr.span())?;
            word.normalize(value)
        } else {
            value
        };
        Ok(Some((value, typed)))
    }
}
