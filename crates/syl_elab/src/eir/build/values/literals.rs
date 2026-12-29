//! Preserve integer widths when an expression loses its assignment context.
use super::{EirBuilder, Env};
use crate::{
    eir::{EirBinaryOp, EirExpr},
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
        // Large decimal constants acquire an extra sign bit in SystemVerilog.
        // Binary arithmetic and comparisons use the hardware operand's width.
        // A shift count has its own type independent of the shifted value.
        // A literal wider than 64 bits has already become a concatenation
        // of self-sized limbs, which may still be narrower than its peer.
        let needs_width = matches!(value, EirExpr::Int(n) if n > i32::MAX as u64)
            || matches!(value, EirExpr::Concat(_));
        if needs_width
            && !matches!(op, Shl | Shr | AShr | AndAnd | OrOr)
            && let Some(ty) = peer_type()
            && matches!(ty.type_name(), Some("UInt" | "Bits" | "SInt"))
        {
            let width = self.width_expr(env.owner, &ty);
            return EirExpr::call("$resize", vec![width, value]);
        }
        value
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
                    .subst_bundle_field_type(env.owner, bundle, field)
                    .subst(&env.type_replacements);
                let width = self.width_expr(env.owner, &ty);
                EirExpr::call("$resize", vec![width, value])
            }
        }
    }
}
