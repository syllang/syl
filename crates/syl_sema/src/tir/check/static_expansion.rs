//! Bound the cost of lowering one static expression. In contrast to a
//! chain of named parameters, its nested muxes have no shared local names.
use crate::{CompileError, ConstEvalError, ir::const_mir::STEP_LIMIT, tir::TypePhaseChecker};
use syl_hir::{HirBodyExpr, HirExprNode as E, MirConstExpr, MirTypeRef};
use syl_syntax::BinaryOp;

// A min/max uses both operands in the comparison and in its result.
fn uses(name: Option<&str>) -> usize {
    if matches!(name, Some("min" | "max")) {
        2
    } else {
        1
    }
}

fn consume(remaining: usize, copies: usize, span: syl_span::Span) -> Result<usize, CompileError> {
    remaining.checked_sub(copies).ok_or_else(|| {
        CompileError::lowering_at(
            ConstEvalError::StepLimitExceeded { limit: STEP_LIMIT },
            span,
        )
    })
}

impl TypePhaseChecker {
    // Direct type applications and array lengths do not pass through
    // expression lowering, but produce the same expanded min/max text.
    pub(in crate::tir) fn check_dimension_expansion(ty: &MirTypeRef) -> Result<(), CompileError> {
        if ty.path().is_some() {
            return Ok(());
        }
        enum Node<'a> {
            Type(&'a MirTypeRef),
            Length(&'a MirConstExpr),
        }
        let mut remaining = STEP_LIMIT;
        let mut pending = vec![(Node::Type(ty), 1usize)];
        while let Some((node, copies)) = pending.pop() {
            remaining = consume(remaining, copies, ty.span())?;
            match node {
                Node::Type(ty) => {
                    if let Some(args) = ty.args() {
                        let n = copies * uses(ty.type_name());
                        pending.extend(args.iter().map(|arg| (Node::Type(arg), n)));
                    } else if let Some((len, elem)) = ty.array() {
                        pending.push((Node::Length(len), copies));
                        pending.push((Node::Type(elem), copies));
                    }
                }
                Node::Length(expr) => {
                    if let Some((name, args)) = expr.builtin() {
                        let n = copies * uses(Some(name));
                        pending.extend(args.iter().map(|arg| (Node::Length(arg), n)));
                    } else if let Some((_, left, right)) = expr.binary() {
                        pending.push((Node::Length(left), copies));
                        pending.push((Node::Length(right), copies));
                    }
                }
            }
        }
        Ok(())
    }

    pub(super) fn check_static_expansion(
        &self,
        expr: &HirBodyExpr,
        natural: bool,
    ) -> Result<(), CompileError> {
        let mut remaining = STEP_LIMIT;
        let mut pending = vec![(expr, 1usize)];
        while let Some((node, copies)) = pending.pop() {
            remaining = consume(remaining, copies, expr.span())?;
            match &node.node {
                E::Group(inner) | E::Unary { expr: inner, .. } | E::Field { base: inner, .. } => {
                    pending.push((inner, copies));
                }
                E::Binary {
                    op: BinaryOp::Sub,
                    left,
                    right,
                } if natural => {
                    // max(a,b)-b has two uses of a and three uses of b.
                    pending.push((left, 2 * copies));
                    pending.push((right, 3 * copies));
                }
                E::Binary { left, right, .. } => {
                    pending.push((left, copies));
                    pending.push((right, copies));
                }
                E::Call { callee, args } => {
                    let n = uses(self.expr_name(callee).as_deref());
                    pending.extend(args.iter().map(|arg| (&arg.value, copies * n)));
                }
                E::Select { arms, .. } => {
                    for arm in arms {
                        pending.push((&arm.pattern, copies));
                        pending.push((&arm.value, copies));
                    }
                }
                E::Match { expr: target, arms } => {
                    pending.push((target, copies));
                    pending.extend(arms.iter().map(|arm| (&arm.value, copies)));
                }
                _ => {}
            }
        }
        Ok(())
    }
}
