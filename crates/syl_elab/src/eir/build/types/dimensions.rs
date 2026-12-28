//! Render array lengths and bound generic dimensions in the owning scope.
use super::EirBuilder;
use crate::{
    eir::{EirBinaryOp, EirBound, EirExpr},
    mir::{MirConstExpr, MirConstExprFacts, MirTypeRef},
};
use syl_hir::DefId;

impl<C: crate::const_eval::ConstValueElaborator + ?Sized> EirBuilder<'_, C> {
    // Resolve constants before moving a result, field or type argument
    // across a package boundary. Only an actual argument has already
    // bound its remaining names. A declaration still needs substitution.
    pub(super) fn canonical_length(
        &self,
        owner: DefId,
        expr: &MirConstExpr,
        bind: bool,
    ) -> MirConstExpr {
        let lower = |e| self.canonical_length(owner, e, bind);
        if let Some((op, a, b)) = expr.binary() {
            return MirConstExpr::binary_expr(op, lower(a), lower(b), expr.span());
        }
        if let Some((op, inner)) = expr.unary() {
            return MirConstExpr::unary_expr(op, lower(inner), expr.span());
        }
        if let Some((name, args)) = expr.builtin()
            && let Some(call) =
                MirConstExpr::nat_builtin(name, args.iter().map(lower).collect(), expr.span())
        {
            return call;
        }
        if expr.ident().is_some() && expr.bound_ident().is_none() {
            if let EirExpr::Int(n) = self.dimension_atom(Some(owner), expr) {
                return MirConstExpr::nat(n, expr.span());
            }
            if bind && let Some(value) = MirTypeRef::nat_expression(expr.clone()).nat_expr() {
                return value.clone();
            }
        }
        expr.clone()
    }

    // Textual dimensions are shared between native specialization and
    // RTL. As in typed parameter expressions, supply a positive sign bit
    // before arithmetic. A later cast cannot recover truncated high bits.
    fn nat_operand(source: &str) -> String {
        if source.parse::<u64>().is_ok() {
            format!("65'd{source}")
        } else {
            format!("65'({source})")
        }
    }

    pub(super) fn math_source(op: syl_hir::math::NatBuiltin, a: &[String]) -> String {
        match (op, a) {
            (syl_hir::math::NatBuiltin::Clog2, [n]) => format!("$clog2({n})"),
            (syl_hir::math::NatBuiltin::Pow2, [n]) => format!("(65'd1 << ({n}))"),
            (syl_hir::math::NatBuiltin::Min | syl_hir::math::NatBuiltin::Max, [a, b]) => {
                let cmp = if op == syl_hir::math::NatBuiltin::Min {
                    "<"
                } else {
                    ">"
                };
                let a = Self::nat_operand(a);
                let b = Self::nat_operand(b);
                format!("({a} {cmp} {b} ? {a} : {b})")
            }
            _ => "0".into(),
        }
    }

    pub(in crate::eir::build) fn length_bound(
        &self,
        owner: Option<DefId>,
        len: &MirConstExpr,
    ) -> EirBound {
        let bound = self.dimension_bound(owner, len, false);
        if (len.binary().is_some() || len.builtin().is_some())
            && !matches!(bound.expr(), EirExpr::Int(_))
        {
            return EirBound::new(format!("32'({})", bound.source()), bound.expr().clone());
        }
        bound
    }

    // A final hardware dimension fits u32, even when its intermediates
    // require 65 bits. Preserve ordinary index sizing for part-selects.
    pub(super) fn width_value(&self, owner: Option<DefId>, ty: &MirTypeRef) -> String {
        let source = self.type_value(owner, ty);
        if (ty.args().is_some()
            || ty
                .nat_expr()
                .is_some_and(|e| e.binary().is_some() || e.builtin().is_some()))
            && source.parse::<u64>().is_err()
        {
            format!("32'({source})")
        } else {
            source
        }
    }

    // The driver checker treats an array's non-affine length as one
    // dimension. A specialized value argument must keep its operations,
    // since its value is recalculated from caller parameters.
    pub(super) fn dimension_bound(
        &self,
        owner: Option<DefId>,
        len: &MirConstExpr,
        value_arg: bool,
    ) -> EirBound {
        if let Some(n) = len.eval_nat(&|name| {
            let arg = MirTypeRef::path_type(vec![name.into()], len.span());
            let def = self.type_def_id(owner, &arg)?;
            let item = self.program.const_by_def(def)?;
            match self
                .elab_const_value(&item.value, &self.type_env(Some(def)))
                .ok()?
            {
                crate::const_eval::ConstValue::Nat(n) => Some(n),
                _ => None,
            }
        }) {
            return EirBound::new(n.to_string(), EirExpr::Int(n));
        }
        if let Some((op, a, b)) = len.binary()
            && let Some(binary) = self.symbolic_binary_op(op)
        {
            let left = self.dimension_bound(owner, a, value_arg);
            let right = self.dimension_bound(owner, b, value_arg);
            // Lower child intrinsics even inside an opaque array bound.
            // Its source is also used directly by SV and native simulation.
            let source = format!(
                "({} {} {})",
                Self::nat_operand(left.source()),
                <&'static str>::from(op),
                Self::nat_operand(right.source())
            );
            // A generated range can cover a suffix such as [1, N + 1).
            // Keep sums as typed arithmetic for the driver checker. The
            // sized source above remains authoritative for RTL and simulation.
            return if value_arg || binary == EirBinaryOp::Add {
                EirBound::new(
                    source,
                    EirExpr::binary(binary, left.expr().clone(), right.expr().clone()),
                )
            } else {
                EirBound::from_source(source)
            };
        }
        if let Some((name, args)) = len.builtin()
            && let Some(op) = syl_hir::math::NatBuiltin::resolve(name)
        {
            // Keep the operands structured so a matching generate loop
            // and array dimension share the same expression tree.
            let operands = args
                .iter()
                .map(|a| self.dimension_bound(owner, a, true))
                .collect::<Vec<_>>();
            let texts = operands
                .iter()
                .map(|v| v.source().to_string())
                .collect::<Vec<_>>();
            let source = Self::math_source(op, &texts);
            return EirBound::new(
                source,
                self.math_expr(op, operands.into_iter().map(|e| e.expr().clone()).collect()),
            );
        }
        EirBound::from_expr(self.dimension_atom(owner, len))
    }

    fn dimension_atom(&self, owner: Option<DefId>, expr: &MirConstExpr) -> EirExpr {
        if let Some(value) = expr.nat_value() {
            return EirExpr::Int(value);
        }
        if let Some(value) = expr.bool_value() {
            return EirExpr::Bool(value);
        }
        if let Some(name) = expr.bound_ident() {
            return EirExpr::ident(name);
        }
        if let Some(name) = expr.ident() {
            return self.type_value_expr(
                owner,
                &MirTypeRef::path_type(vec![name.into()], expr.span()),
            );
        }
        EirExpr::ident(expr.fact_key())
    }
}
