//! Preserve integer widths when an expression loses its assignment context.
use super::{EirBuilder, Env};
use crate::{
    eir::{EirBinaryOp, EirExpr, EirUnaryOp},
    mir::MirTypeRef,
    program::ElabExpr,
};

impl<C: crate::const_eval::ConstValueElaborator + ?Sized> EirBuilder<'_, C> {
    pub(super) fn operand_type(&self, expr: &ElabExpr, env: &Env) -> Option<MirTypeRef> {
        if let Some(var) = expr.wire_name().and_then(|name| env.var(name)) {
            return Some(var.ty.clone());
        }
        let ty = self.program.expr_type(env.owner?, expr)?;
        self.tir_to_mir_type(ty, expr.span())
            .map(|ty| ty.subst(&env.type_replacements))
    }

    pub(in crate::eir::build) fn integer_operand(
        &self,
        op: EirBinaryOp,
        value: EirExpr,
        env: &Env,
        peer_type: impl FnOnce() -> Option<MirTypeRef>,
    ) -> EirExpr {
        use EirBinaryOp::*;
        // A shift distance has its own type, independent of the shifted value.
        if matches!(op, Shl | Shr | AShr | AndAnd | OrOr) {
            return value;
        }
        let magnitude = match &value {
            EirExpr::Unary {
                op: EirUnaryOp::Neg,
                expr,
            } => expr.as_ref(),
            other => other,
        };
        // Very wide literals have already become concatenations of limbs.
        let wide = match magnitude {
            EirExpr::Int(n) => *n > i32::MAX as u64,
            EirExpr::Concat(_) => true,
            _ => return value,
        };
        let Some(ty) = peer_type() else { return value };
        // $signed makes even a small decimal self-sized (at least 32 bits).
        // Size it before the signed cast so arithmetic wraps at the Syl width.
        match ty.type_name() {
            Some("SInt") if ty.array().is_none() => {}
            Some("UInt" | "Bits") if wide => {}
            _ => return value,
        }
        let resize = |n| EirExpr::call("$resize", vec![self.width_expr(env.owner, &ty), n]);
        match value {
            // A concatenation is unsigned. Extend its magnitude before negating.
            EirExpr::Unary {
                op: EirUnaryOp::Neg,
                expr,
            } => EirExpr::unary(EirUnaryOp::Neg, resize(*expr)),
            _ => resize(value),
        }
    }

    pub(in crate::eir::build) fn aggregate_part(
        &self,
        bundle: &MirTypeRef,
        field: &MirTypeRef,
        value: EirExpr,
        env: &Env,
    ) -> EirExpr {
        use EirBinaryOp::*;
        // Each concatenation element is self-determined. Give constants and
        // expressions their field width before packing them into the bundle.
        match value {
            EirExpr::Ident(_)
            | EirExpr::Index { .. }
            | EirExpr::Slice { .. }
            | EirExpr::IndexedPartSelect { .. }
            | EirExpr::Bool(_) => value,
            // Comparisons and logical operators always produce one bit in SV.
            EirExpr::Binary {
                op: Eq | NotEq | Lt | LtEq | Gt | GtEq | OrOr | AndAnd,
                ..
            } if field.type_name() == Some("Bit") => value,
            EirExpr::Call { ref name, .. } if name == "$resize" => value,
            _ => {
                let ty = self
                    .subst_field_type(env.owner, bundle, field)
                    .subst(&env.type_replacements);
                let width = self.width_expr(env.owner, &ty);
                EirExpr::call("$resize", vec![width, value])
            }
        }
    }
}
