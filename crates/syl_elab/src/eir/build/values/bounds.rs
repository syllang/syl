//! Bounds checks that require the actual index after static expansion.
use super::{EirBuilder, Env};
use crate::{CompileError, eir::EirExpr, mir::MirTypeRef};

impl<C: crate::const_eval::ConstValueElaborator + ?Sized> EirBuilder<'_, C> {
    // DRC checks the projected branches of a selection. For fills and
    // selections with no place to project, use the declared shape here.
    pub(in crate::eir::build) fn index_source(
        &self,
        value: EirExpr,
        index: Option<&EirExpr>,
        env: &Env,
        types: impl FnOnce() -> (Option<MirTypeRef>, Option<MirTypeRef>),
    ) -> EirExpr {
        if !Self::is_fill(&value) && !Self::computed_selection(&value) {
            return value;
        }
        let (Some(ty), index_ty) = types() else {
            return EirExpr::unsupported("a computed projection needs a known packed type");
        };
        if let Some(index) = index {
            let limit = match ty.array() {
                Some((len, _)) => self.length_bound(env.owner, len),
                None => self.width_bound(env.owner, &ty),
            };
            let size = Self::eval_local_nat_expr(limit.expr(), env);
            let upper = self.computed_index_upper(index, index_ty.as_ref(), env);
            if !matches!((upper, size), (Some(i), Some(n)) if i < n) {
                self.bound_error.borrow_mut().get_or_insert_with(|| {
                    CompileError::lowering_at(
                        crate::TirError::TypeMismatch {
                            expected: format!("index within bounds 0..{}", limit.source()),
                            actual: format!("index {}", index.fact_key()),
                        },
                        ty.span(),
                    )
                });
            }
        }
        if Self::needs_fill_context(&value) {
            EirExpr::call("$resize", vec![self.width_expr(env.owner, &ty), value])
        } else {
            value
        }
    }

    fn computed_index_upper(
        &self,
        index: &EirExpr,
        ty: Option<&MirTypeRef>,
        env: &Env,
    ) -> Option<u64> {
        use crate::eir::EirBinaryOp as B;
        let mask = |w: u64| 1_u64.checked_shl(w.try_into().ok()?)?.checked_sub(1);
        match index {
            EirExpr::Int(i) => Some(*i),
            EirExpr::Zero => Some(0),
            // The same syntax can select one packed bit or a memory word.
            EirExpr::Index { .. } => mask(Self::eval_local_nat_expr(
                &self.width_expr(env.owner, ty?),
                env,
            )?),
            EirExpr::IndexedPartSelect { width, .. } => {
                mask(Self::eval_local_nat_expr(width.expr(), env)?)
            }
            EirExpr::Binary {
                op: B::Lt | B::LtEq | B::Gt | B::GtEq | B::Eq | B::NotEq,
                ..
            } => Some(1),
            EirExpr::Binary {
                op: B::Shr,
                left,
                right,
            } => {
                let n = self.computed_index_upper(left, ty, env)?;
                let shift = match **right {
                    EirExpr::Int(shift) => shift.min(64) as u32,
                    _ => 0,
                };
                Some(n.checked_shr(shift).unwrap_or(0))
            }
            EirExpr::Binary {
                op: op @ (B::Add | B::Mul),
                left,
                right,
            } => {
                let lhs = self.computed_index_upper(left, None, env)?;
                let rhs = self.computed_index_upper(right, None, env)?;
                if *op == B::Add {
                    lhs.checked_add(rhs)
                } else {
                    lhs.checked_mul(rhs)
                }
            }
            _ => mask(self.fixed_width(index, env)?),
        }
    }

    fn computed_selection(expr: &EirExpr) -> bool {
        fn has_place(expr: &EirExpr) -> bool {
            match expr.projection_root() {
                EirExpr::Ident(_) => true,
                EirExpr::Mux {
                    then_value,
                    else_value,
                    ..
                } => has_place(then_value) || has_place(else_value),
                EirExpr::Select { arms, default, .. } => {
                    has_place(default) || arms.iter().any(|arm| has_place(arm.value()))
                }
                _ => false,
            }
        }
        matches!(
            expr.projection_root(),
            EirExpr::Select { .. } | EirExpr::Mux { .. }
        ) && !has_place(expr)
    }

    pub(super) fn needs_fill_context(value: &EirExpr) -> bool {
        match value {
            EirExpr::Zero | EirExpr::HighZ => true,
            EirExpr::Mux {
                then_value,
                else_value,
                ..
            } => Self::needs_fill_context(then_value) && Self::needs_fill_context(else_value),
            EirExpr::Select { arms, default, .. } => {
                Self::needs_fill_context(default)
                    && arms.iter().all(|arm| Self::needs_fill_context(arm.value()))
            }
            _ => false,
        }
    }

    pub(in crate::eir::build) fn size_part_source(
        &self,
        value: &mut EirExpr,
        env: &Env,
        ty: impl FnOnce() -> Option<crate::mir::MirTypeRef>,
    ) {
        if Self::needs_fill_context(value) {
            let source = std::mem::replace(value, EirExpr::Zero);
            *value = self.index_source(source, None, env, || (ty(), None));
        }
    }

    fn is_fill(value: &EirExpr) -> bool {
        match value {
            EirExpr::Call { name, args } if name == "$resize" && args.len() == 2 => {
                Self::is_fill(&args[1])
            }
            EirExpr::Index { value, .. }
            | EirExpr::IndexedPartSelect { value, .. }
            | EirExpr::Slice { value, .. } => Self::is_fill(value),
            _ => Self::needs_fill_context(value),
        }
    }

    pub(in crate::eir::build) fn eval_local_nat_expr(expr: &EirExpr, env: &Env) -> Option<u64> {
        match expr {
            EirExpr::Int(value) => Some(*value),
            EirExpr::Unary { op, expr } => {
                use crate::eir::EirUnaryOp::*;
                let n = Self::eval_local_nat_expr(expr, env)?;
                match op {
                    Signed | Unsigned => Some(n),
                    Neg => Some(n.wrapping_neg()),
                    _ => None,
                }
            }
            EirExpr::Call { name, args } if name == "$resize" && args.len() == 2 => {
                let w = Self::eval_local_nat_expr(&args[0], env)?;
                let n = Self::eval_local_nat_expr(&args[1], env)?;
                Some(if w >= 64 { n } else { n & ((1u64 << w) - 1) })
            }
            EirExpr::Call { name, args } if name == "$clog2" && args.len() == 1 => {
                syl_hir::math::NatBuiltin::Clog2
                    .evaluate(&[Self::eval_local_nat_expr(&args[0], env)?])
            }
            EirExpr::Mux {
                cond,
                then_value,
                else_value,
            } => {
                let pred = Self::eval_local_nat_expr(cond, env)?;
                Self::eval_local_nat_expr(if pred != 0 { then_value } else { else_value }, env)
            }
            EirExpr::Select { arms, default, .. } => {
                for arm in arms {
                    let selected = match arm.guard() {
                        EirExpr::Bool(value) => *value,
                        guard => Self::eval_local_nat_expr(guard, env)? != 0,
                    };
                    if selected {
                        return Self::eval_local_nat_expr(arm.value(), env);
                    }
                }
                Self::eval_local_nat_expr(default, env)
            }
            EirExpr::Ident(name) => env.var(name).and_then(|var| {
                if matches!(&var.code, EirExpr::Ident(inner) if inner == name) {
                    None
                } else {
                    Self::eval_local_nat_expr(&var.code, env)
                }
            }),
            EirExpr::Binary { op, left, right } => {
                let lhs = Self::eval_local_nat_expr(left, env)?;
                let rhs = Self::eval_local_nat_expr(right, env)?;
                match op {
                    crate::eir::EirBinaryOp::Eq => Some((lhs == rhs).into()),
                    crate::eir::EirBinaryOp::NotEq => Some((lhs != rhs).into()),
                    crate::eir::EirBinaryOp::LtEq => Some((lhs <= rhs).into()),
                    crate::eir::EirBinaryOp::GtEq => Some((lhs >= rhs).into()),
                    crate::eir::EirBinaryOp::AShr => {
                        let EirExpr::Unary {
                            op: crate::eir::EirUnaryOp::Signed,
                            expr,
                        } = left.as_ref()
                        else {
                            return None;
                        };
                        let EirExpr::Call { name, args } = expr.as_ref() else {
                            return None;
                        };
                        if name != "$resize" {
                            return None;
                        }
                        let w = Self::eval_local_nat_expr(args.first()?, env)?;
                        if !(1..=64).contains(&w) {
                            return None;
                        }
                        let pad = 64 - w;
                        let signed = ((lhs << pad) as i64) >> pad;
                        Some(((signed >> rhs.min(63)) as u64) & (u64::MAX >> pad))
                    }
                    crate::eir::EirBinaryOp::Shr => {
                        Some(lhs.checked_shr(rhs.min(64) as u32).unwrap_or(0))
                    }
                    crate::eir::EirBinaryOp::Lt => Some((lhs < rhs).into()),
                    crate::eir::EirBinaryOp::Gt => Some((lhs > rhs).into()),
                    crate::eir::EirBinaryOp::Add => lhs.checked_add(rhs),
                    crate::eir::EirBinaryOp::Sub => Some(lhs.saturating_sub(rhs)),
                    crate::eir::EirBinaryOp::Mul => lhs.checked_mul(rhs),
                    crate::eir::EirBinaryOp::Div if rhs != 0 => Some(lhs / rhs),
                    crate::eir::EirBinaryOp::Rem if rhs != 0 => Some(lhs % rhs),
                    crate::eir::EirBinaryOp::Shl => lhs.checked_shl(rhs.try_into().ok()?),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    pub(in crate::eir::build) fn memory_depth(&self, memory: &EirExpr, env: &Env) -> Option<u64> {
        let info = env
            .vars
            .values()
            .find(|v| v.is_memory && &v.code == memory)?;
        let (len, _) = info.ty.array()?;
        Self::eval_local_nat_expr(self.length_bound(env.owner, len).expr(), env)
    }

    pub(in crate::eir::build) fn check_expanded_bound(
        &self,
        bounds: Option<(u64, u64)>,
        index: &EirExpr,
        span: syl_span::Span,
        env: &Env,
    ) {
        let Some((n, size)) = bounds else {
            return;
        };
        if let Some(i) = Self::eval_local_nat_expr(index, env)
            && i.checked_add(size).is_none_or(|end| end > n)
        {
            self.bound_error.borrow_mut().get_or_insert_with(|| {
                CompileError::lowering_at(
                    crate::TirError::TypeMismatch {
                        expected: format!("access of width {size} within bounds 0..{n}"),
                        actual: format!("index {i}"),
                    },
                    span,
                )
            });
        }
    }

    // Push constant bit selections through casts and shifts before the
    // simulator and the RTL backend construct their dependency graphs.
    pub(super) fn project_bit(&self, value: &EirExpr, bit: u64, env: &Env) -> Option<EirExpr> {
        use crate::eir::{EirBinaryOp as B, EirExpr::*, EirUnaryOp as U};
        let select = |x: &EirExpr, i| {
            self.project_bit(x, i, env)
                .unwrap_or_else(|| EirExpr::index(x.clone(), Int(i)))
        };
        let number = |x| Self::eval_local_nat_expr(x, env);
        match value {
            Unary {
                op: U::Unsigned | U::Signed,
                expr,
            } => Some(select(expr, bit)),
            Call { name, args }
                if name == "$part_select" && args.len() == 3 && bit < number(&args[2])? =>
            {
                Some(select(&args[0], number(&args[1])?.checked_add(bit)?))
            }
            Call { name, args }
                if name == "$resize" && args.len() == 2 && bit < number(&args[0])? =>
            {
                let Unary {
                    op: op @ (U::Signed | U::Unsigned),
                    expr,
                } = &args[1]
                else {
                    return None;
                };
                let w = self.fixed_width(expr, env)?;
                if bit < w {
                    Some(select(expr, bit))
                } else if *op == U::Signed {
                    Some(select(expr, w.checked_sub(1)?))
                } else {
                    Some(Zero)
                }
            }
            Binary {
                op: op @ (B::Shr | B::AShr),
                left,
                right,
            } => {
                let w = self.fixed_width(left, env)?;
                let i = bit.saturating_add(number(right)?);
                if i < w {
                    Some(select(left, i))
                } else if *op == B::AShr {
                    Some(select(left, w.checked_sub(1)?))
                } else {
                    Some(Zero)
                }
            }
            _ => None,
        }
    }

    fn fixed_width(&self, expr: &EirExpr, env: &Env) -> Option<u64> {
        use crate::eir::EirExpr::*;
        let number = |x| Self::eval_local_nat_expr(x, env);
        match expr {
            Ident(_) => {
                let v = env
                    .vars
                    .values()
                    .find(|v| !v.is_memory && &v.code == expr)?;
                number(&self.width_expr(env.owner, &v.ty))
            }
            Unary { expr, .. } => self.fixed_width(expr, env),
            Slice { high, low, .. } => number(high.expr())?
                .checked_sub(number(low.expr())?)?
                .checked_add(1),
            Call { name, args } if name == "$resize" => number(args.first()?),
            Call { name, args } if name == "$part_select" => number(args.get(2)?),
            _ => None,
        }
    }
}
