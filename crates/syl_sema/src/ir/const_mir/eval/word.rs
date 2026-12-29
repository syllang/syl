//! Const MIR stores hardware scalar *bits* in a u64. Keep arithmetic in the
//! declaration's domain until the value crosses that representation boundary.
use super::{ConstEvalEnv, ConstEvaluator};
use crate::{
    CompileError, ConstEvalError, TirError,
    ir::const_mir::{ConstExpr, ConstExprKind, ConstKind, ConstValue, checked_integer_binary},
    tir::ScalarDomain,
};
use syl_hir::{MirBinaryOp as B, MirUnaryOp as U};
use syl_span::Span;

#[derive(Clone, Copy)]
struct Word {
    width: u64,
    signed: bool,
}

impl Word {
    fn encode(self, value: i128, span: Span) -> Result<u64, CompileError> {
        if self.width > 64 {
            return u64::try_from(value).map_err(|_| {
                CompileError::lowering_at(
                    TirError::TypeMismatch {
                        expected: "a constant scalar representable in 64 bits".into(),
                        actual: format!("{}-bit value {value}", self.width),
                    },
                    span,
                )
            });
        }
        Ok((value as u64) & (u64::MAX >> (64 - self.width)))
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
                return Some(op.domain(*width, self.domain(value)));
            }
            _ => {}
        }
        let widths = self.program_layout?.widths.as_ref()?;
        if let ConstExprKind::Call { callee, .. } = expr.kind() {
            return widths.result_domain(*callee);
        }
        widths.expression_domain(expr.origin()?)
    }

    // A comparison can have two unnamed operands (e.g. S + 1 < 0). Find
    // the hardware type without looking through a natural declaration.
    fn comparison_domain(&self, expr: &ConstExpr) -> Option<ScalarDomain> {
        if let Some(domain) = self.domain(expr) {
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
            let word = Word { width, signed };
            let (Some((a, _)), Some((b, _))) = (
                self.operand(left, env, word)?,
                self.operand(right, env, word)?,
            ) else {
                return Ok(Some(ConstValue::Unknown(ConstKind::Bool)));
            };
            return Ok(Some(ConstValue::Bool(match op {
                B::Eq => a == b,
                B::NotEq => a != b,
                B::Lt => a < b,
                B::LtEq => a <= b,
                B::Gt => a > b,
                B::GtEq => a >= b,
                _ => unreachable!(),
            })));
        }
        if !arithmetic(expr) {
            return Ok(None);
        }
        let Some(ScalarDomain::Word { width, signed }) = self.domain(expr).or(expected) else {
            return Ok(None);
        };
        let Some(width @ 1..) = width else {
            return Ok(Some(ConstValue::Unknown(ConstKind::Nat)));
        };
        let word = Word { width, signed };
        let result = self.integer_operation(expr, env, word)?;
        Ok(Some(match result {
            Some((value, _)) => ConstValue::Nat(word.encode(value, expr.span())?),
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
    ) -> Result<Option<(i128, bool)>, CompileError> {
        let domain = self.domain(expr);
        if domain.is_none() && arithmetic(expr) {
            self.consume_step(expr.span())?;
            return self.integer_operation(expr, env, word);
        }
        match self.mir_expr_value(expr, env)? {
            ConstValue::Nat(bits) => match domain {
                Some(ScalarDomain::Word {
                    width: Some(width @ 1..),
                    signed,
                }) => Ok(Some((Word { width, signed }.decode(bits), true))),
                Some(ScalarDomain::Word { .. }) => Ok(None),
                _ => Ok(Some((i128::from(bits), false))),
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
    ) -> Result<Option<(i128, bool)>, CompileError> {
        let invalid =
            || CompileError::lowering_at(ConstEvalError::InvalidConstBinaryExpression, expr.span());
        let (value, typed) = match expr.kind() {
            ConstExprKind::Unary { op, expr: value } => {
                let Some((n, typed)) = self.operand(value, env, word)? else {
                    return Ok(None);
                };
                (
                    if *op == U::Neg {
                        n.checked_neg().ok_or_else(invalid)?
                    } else {
                        !n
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
                let value = match op {
                    B::Mul if typed && word.width <= 64 => a.wrapping_mul(b),
                    B::Shl if typed && word.width <= 64 && b >= 0 => {
                        if b >= i128::from(word.width) {
                            0
                        } else {
                            a << b
                        }
                    }
                    B::Shr if typed && b >= 0 => {
                        i128::from(word.encode(a, expr.span())?) >> b.min(64)
                    }
                    _ => checked_integer_binary(*op, a, b, expr.span())?.ok_or_else(invalid)?,
                };
                (value, typed)
            }
            _ => unreachable!("only integer operations enter this path"),
        };
        let value = if typed {
            word.decode(word.encode(value, expr.span())?)
        } else {
            value
        };
        Ok(Some((value, typed)))
    }
}
