use super::{TirConstEnv, TirConstValue};
use crate::{
    hir::{HirBodyExpr, HirExprNode},
    tir::{ScalarDomain, TypePhaseChecker},
};
use syl_hir::{HirMatchArm, MirPattern};
use syl_syntax::BinaryOp;

impl TirConstEnv {
    // Matching a scalar tests its stored bits. A negative signed constant
    // must not become zero by evaluating its initializer as a natural.
    pub(in crate::tir) fn condition_bit(
        &self,
        expr: &HirBodyExpr,
        checker: &TypePhaseChecker,
    ) -> Option<bool> {
        if ScalarDomain::of(&checker.infer_expr_type(self.owner, expr)).is_some() {
            match self.word_value(expr, checker).ok()?? {
                TirConstValue::Nat(n) => Some(n != 0),
                TirConstValue::Word(word) => Some(!word.is_zero()),
                _ => None,
            }
        } else {
            self.const_nat_value(expr, checker).map(|n| n != 0)
        }
    }

    pub(in crate::tir) fn selected_match_value<'a>(
        &self,
        target: &HirBodyExpr,
        arms: &'a [HirMatchArm],
        checker: &TypePhaseChecker,
    ) -> Option<&'a HirBodyExpr> {
        for arm in arms {
            let matched = match &arm.pattern {
                MirPattern::Int(n, _) | MirPattern::NegativeInt(n, _) => {
                    let ty = checker.infer_expr_type(self.owner, target);
                    if ScalarDomain::of(&ty).is_some() {
                        match self.word_value(target, checker).ok()?? {
                            TirConstValue::Word(word) => word.matches_pattern(&arm.pattern)?,
                            TirConstValue::Nat(bits)
                                if matches!(arm.pattern, MirPattern::NegativeInt(..)) =>
                            {
                                bits == ScalarDomain::negative_pattern(&ty, *n)?
                            }
                            TirConstValue::Nat(bits) => bits == *n,
                            _ => return None,
                        }
                    } else {
                        matches!(arm.pattern, MirPattern::Int(..))
                            && self.const_nat_value(target, checker)? == *n
                    }
                }
                MirPattern::Bool(b, _) => self.const_bool_value(target, checker)? == *b,
                MirPattern::Wildcard(_) => true,
                _ => return None,
            };
            if matched {
                return Some(&arm.value);
            }
        }
        None
    }

    pub(in crate::tir) fn const_bool_value(
        &self,
        expr: &HirBodyExpr,
        checker: &TypePhaseChecker,
    ) -> Option<bool> {
        self.evaluating_expr(expr, |env| env.const_bool_value_inner(expr, checker))
    }

    fn const_bool_value_inner(
        &self,
        expr: &HirBodyExpr,
        checker: &TypePhaseChecker,
    ) -> Option<bool> {
        match &expr.node {
            HirExprNode::Bool(value) => Some(*value),
            HirExprNode::Ident(_) => self
                .local_binding(expr, checker)
                .and_then(|binding| match &binding.value {
                    Some(TirConstValue::Bool(value)) => Some(*value),
                    _ => None,
                })
                .or_else(|| {
                    self.follow_const(expr, checker, |env, item| {
                        env.const_bool_value(&item.value, checker)
                    })
                }),
            HirExprNode::Call { callee, .. }
                if checker.expr_name(callee).as_deref() == Some("bits_of") =>
            {
                None
            }
            HirExprNode::Call { .. } => self.const_mir_value(expr, checker).and_then(|value| {
                if let TirConstValue::Bool(value) = value {
                    Some(value)
                } else {
                    None
                }
            }),
            HirExprNode::Group(expr) => self.const_bool_value(expr, checker),
            HirExprNode::Field { base, field } => self
                .const_struct_value(base, checker)
                .and_then(|value| value.field_bool(field))
                .or_else(|| {
                    self.field_value_expr(base, field, checker)
                        .and_then(|(env, value)| env.const_bool_value(value, checker))
                }),
            HirExprNode::Unary {
                op: syl_syntax::UnaryOp::Not | syl_syntax::UnaryOp::NotWord,
                expr,
            } => self.const_bool_value(expr, checker).map(|value| !value),
            HirExprNode::Binary { op, left, right }
                if matches!(
                    op,
                    BinaryOp::EqEq
                        | BinaryOp::EqWord
                        | BinaryOp::NotEq
                        | BinaryOp::Lt
                        | BinaryOp::LtEq
                        | BinaryOp::Gt
                        | BinaryOp::GtEq
                ) && [left, right].iter().any(|arg| {
                    ScalarDomain::of(&checker.infer_expr_type(self.owner, arg)).is_some()
                }) =>
            {
                // Compare hardware values through the same MIR path used by
                // functions. The natural evaluator saturates subtraction.
                match self.const_mir_value(expr, checker)? {
                    TirConstValue::Bool(value) => Some(value),
                    _ => None,
                }
            }
            HirExprNode::Binary {
                op, left, right, ..
            } => self.const_binary_bool_value(*op, left, right, checker),
            _ => None,
        }
    }

    fn const_binary_bool_value(
        &self,
        op: BinaryOp,
        left: &HirBodyExpr,
        right: &HirBodyExpr,
        checker: &TypePhaseChecker,
    ) -> Option<bool> {
        match op {
            BinaryOp::EqEq | BinaryOp::EqWord => {
                if let (Some(lhs), Some(rhs)) = (
                    self.const_nat_value(left, checker),
                    self.const_nat_value(right, checker),
                ) {
                    return Some(lhs == rhs);
                }
                if let (Some(lhs), Some(rhs)) = (
                    self.const_bool_value(left, checker),
                    self.const_bool_value(right, checker),
                ) {
                    return Some(lhs == rhs);
                }
                None
            }
            BinaryOp::NotEq => {
                if let (Some(lhs), Some(rhs)) = (
                    self.const_nat_value(left, checker),
                    self.const_nat_value(right, checker),
                ) {
                    return Some(lhs != rhs);
                }
                if let (Some(lhs), Some(rhs)) = (
                    self.const_bool_value(left, checker),
                    self.const_bool_value(right, checker),
                ) {
                    return Some(lhs != rhs);
                }
                None
            }
            BinaryOp::Lt => {
                Some(self.const_nat_value(left, checker)? < self.const_nat_value(right, checker)?)
            }
            BinaryOp::LtEq => {
                Some(self.const_nat_value(left, checker)? <= self.const_nat_value(right, checker)?)
            }
            BinaryOp::Gt => {
                Some(self.const_nat_value(left, checker)? > self.const_nat_value(right, checker)?)
            }
            BinaryOp::GtEq => {
                Some(self.const_nat_value(left, checker)? >= self.const_nat_value(right, checker)?)
            }
            BinaryOp::AndAnd | BinaryOp::OrOr => {
                // A decisive left operand short-circuits. When it remains
                // symbolic, a decisive right operand still fixes the result.
                let decisive = op == BinaryOp::OrOr;
                match self.const_bool_value(left, checker) {
                    Some(b) if b == decisive => Some(b),
                    Some(_) => self.const_bool_value(right, checker),
                    None => self
                        .const_bool_value(right, checker)
                        .filter(|b| *b == decisive),
                }
            }
            _ => None,
        }
    }

    pub(in crate::tir) fn const_range_bounds(
        &self,
        expr: &HirBodyExpr,
        checker: &TypePhaseChecker,
    ) -> Option<(u64, u64)> {
        let HirExprNode::Range { start, end } = &expr.node else {
            return None;
        };
        Some((
            self.const_nat_value(start, checker)?,
            self.const_nat_value(end, checker)?,
        ))
    }

    pub(in crate::tir) fn const_nat_value(
        &self,
        expr: &HirBodyExpr,
        checker: &TypePhaseChecker,
    ) -> Option<u64> {
        self.evaluating_expr(expr, |env| env.const_nat_value_inner(expr, checker))
    }

    fn const_nat_value_inner(&self, expr: &HirBodyExpr, checker: &TypePhaseChecker) -> Option<u64> {
        match &expr.node {
            HirExprNode::Int(value) => u64::try_from(*value).ok(),
            HirExprNode::Unary {
                op: syl_syntax::UnaryOp::Neg,
                expr,
            } => self.const_nat_value(expr, checker)?.checked_neg(),
            HirExprNode::Ident(_) => self
                .local_binding(expr, checker)
                .and_then(|binding| match &binding.value {
                    Some(TirConstValue::Nat(value)) => Some(*value),
                    _ => None,
                })
                .or_else(|| {
                    self.follow_const(expr, checker, |env, item| {
                        env.const_nat_value(&item.value, checker)
                    })
                }),
            HirExprNode::Call { callee, args }
                if args.len() == 1
                    && matches!(
                        checker.expr_name(callee).as_deref(),
                        Some(
                            "UInt"
                                | "Bits"
                                | "SInt"
                                | "as_uint"
                                | "as_bits"
                                | "as_sint"
                                | "zext"
                                | "sext"
                                | "truncate"
                                | "resize"
                        )
                    ) =>
            {
                let op = checker.expr_name(callee)?;
                let arg = &args[0].value;
                let n = match &arg.node {
                    HirExprNode::Unary {
                        op: syl_syntax::UnaryOp::Neg,
                        expr,
                    } => self.const_nat_value(expr, checker)?.wrapping_neg(),
                    HirExprNode::Int(n) => *n as u64,
                    _ => self.const_nat_value(arg, checker)?,
                };
                if matches!(op.as_str(), "as_uint" | "as_bits" | "as_sint") {
                    return Some(n);
                }
                let HirExprNode::GenericApp { args: types, .. } = &callee.node else {
                    return None;
                };
                let width = checker.type_nat(self.owner, types.first()?)?;
                let source = checker.infer_expr_type(self.owner, arg);
                let signed = op == "sext"
                    || op == "resize" && matches!(source, crate::tir::TirType::SInt { .. });
                let n = if signed
                    && let Some(w @ 1..=63) = checker.packed_width(&source)
                    && (n >> (w - 1)) & 1 == 1
                {
                    n | (u64::MAX << w)
                } else {
                    n
                };
                Some(if width >= 64 {
                    n
                } else {
                    n & ((1u64 << width) - 1)
                })
            }
            HirExprNode::Call { callee, .. }
                if checker.expr_name(callee).as_deref() == Some("bits_of") =>
            {
                let HirExprNode::GenericApp { args, .. } = &callee.node else {
                    return None;
                };
                checker.packed_width(
                    &checker
                        .type_from_mir_type_ref(self.owner, args.first()?)
                        .ok()?,
                )
            }
            HirExprNode::Call { .. } => self.const_mir_value(expr, checker).and_then(|value| {
                if let TirConstValue::Nat(value) = value {
                    Some(value)
                } else {
                    None
                }
            }),
            HirExprNode::Match { expr, arms } => {
                let value = self.selected_match_value(expr, arms, checker)?;
                self.const_nat_value(value, checker)
            }
            HirExprNode::Select { arms, .. } => {
                let mut fallback = None;
                for arm in arms {
                    if matches!(&arm.pattern.node, HirExprNode::Ident(name) if name == "default") {
                        fallback = Some(&arm.value);
                    } else if self
                        .const_bool_value(&arm.pattern, checker)
                        .or_else(|| self.condition_bit(&arm.pattern, checker))?
                    {
                        return self.const_nat_value(&arm.value, checker);
                    }
                }
                self.const_nat_value(fallback?, checker)
            }
            HirExprNode::Group(expr) => self.const_nat_value(expr, checker),
            HirExprNode::Field { base, field } => self
                .const_struct_value(base, checker)
                .and_then(|value| value.field_nat(field))
                .or_else(|| {
                    self.field_value_expr(base, field, checker)
                        .and_then(|(env, value)| env.const_nat_value(value, checker))
                }),
            HirExprNode::Binary {
                op, left, right, ..
            } => {
                let lhs = self.const_nat_value(left, checker)?;
                let rhs = self.const_nat_value(right, checker)?;
                match op {
                    BinaryOp::AndWord => Some(lhs & rhs),
                    BinaryOp::OrWord => Some(lhs | rhs),
                    BinaryOp::XorWord => Some(lhs ^ rhs),
                    BinaryOp::Add => lhs.checked_add(rhs),
                    BinaryOp::Sub => Some(lhs.saturating_sub(rhs)),
                    BinaryOp::Mul => lhs.checked_mul(rhs),
                    BinaryOp::Div if rhs != 0 => Some(lhs / rhs),
                    BinaryOp::Rem if rhs != 0 => Some(lhs % rhs),
                    BinaryOp::Shr | BinaryOp::AShr => {
                        let ty = checker.infer_expr_type(self.owner, left);
                        if (*op == BinaryOp::AShr || matches!(ty, crate::tir::TirType::SInt { .. }))
                            && let Some(w @ 1..=64) = checker.packed_width(&ty)
                        {
                            let pad = 64 - w;
                            let signed = ((lhs << pad) as i64) >> pad;
                            return Some(((signed >> rhs.min(63)) as u64) & (u64::MAX >> pad));
                        }
                        Some(lhs.checked_shr(rhs.min(64) as u32).unwrap_or(0))
                    }
                    BinaryOp::Shl => syl_hir::MirBinaryOp::Shl.eval_nat(lhs, rhs),
                    _ => None,
                }
            }
            _ => None,
        }
    }
}
