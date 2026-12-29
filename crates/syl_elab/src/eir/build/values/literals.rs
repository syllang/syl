//! Preserve integer widths when an expression loses its assignment context.
use super::{ConstValue, EirBuilder, ElabExprNode, Env};
use crate::{
    eir::{EirBinaryOp, EirExpr, EirUnaryOp},
    mir::MirTypeRef,
    program::ElabExpr,
};
use syl_sema::ir::const_mir::ConstWord;

impl EirExpr {
    pub(in crate::eir::build) fn constant_word(word: &ConstWord) -> Self {
        let cast = if word.is_signed() {
            EirUnaryOp::Signed
        } else {
            EirUnaryOp::Unsigned
        };
        Self::unary(cast, Self::packed_integer(word.width(), word.limbs()))
    }
}

impl<C: crate::const_eval::ConstValueElaborator + ?Sized> EirBuilder<'_, C> {
    // A fixed-width constant has the same arithmetic and signedness as a
    // hardware assignment. It is inlined, so restore the declaration width
    // explicitly. Leave runtime reads to the constant evaluator to diagnose.
    pub(in crate::eir::build) fn hardware_constant(
        &self,
        value: &ElabExpr,
        declared: Option<&MirTypeRef>,
        env: &Env,
    ) -> Option<(EirExpr, MirTypeRef, Option<ConstValue>)> {
        let ty = declared
            .map(|ty| ty.subst(&env.type_replacements))
            .or_else(|| self.operand_type(value, env))?;
        let cast = match ty.type_name()? {
            "SInt" => EirUnaryOp::Signed,
            "UInt" | "Bits" | "Bit" => EirUnaryOp::Unsigned,
            _ => return None,
        };
        if ty.array().is_some() || !self.elab_read_places(value, env).is_empty() {
            return None;
        }
        // A local constant alias already carries its checked hardware type.
        if let Some(source) = value.wire_name().and_then(|name| env.var(name))
            && source.ty.type_name() == ty.type_name()
            && matches!(source.code, EirExpr::Unary { op, .. } if op == cast)
        {
            return Some((source.code.clone(), ty, source.constant_word.clone()));
        }
        let width = self.width_expr(env.owner, &ty);
        // Const MIR keeps each operation's operand width. Use its packed
        // value for both the wire and later calls. Symbolic expressions
        // keep their hardware representation.
        let (raw, word) = match self.folded_hardware_value(value, env) {
            Some((bits, scalar)) => (bits, Some(scalar)),
            None => (self.hardware_initializer(value, &width, env), None),
        };
        if let Some(ConstValue::Word(bits)) = &word
            && width == EirExpr::Int(bits.width())
            && bits.is_signed() == (cast == EirUnaryOp::Signed)
        {
            return Some((raw, ty, word));
        }
        let code = EirExpr::call("$resize", vec![width, raw]);
        Some((EirExpr::unary(cast, code), ty, word))
    }

    fn folded_hardware_value(&self, expr: &ElabExpr, env: &Env) -> Option<(EirExpr, ConstValue)> {
        let value = self.elab_const_value(expr, env).ok()?;
        let bits = match &value {
            ConstValue::Nat(n) => EirExpr::Int(*n),
            ConstValue::Word(word) => EirExpr::constant_word(word),
            _ => return None,
        };
        Some((bits, value))
    }

    fn hardware_initializer(&self, value: &ElabExpr, width: &EirExpr, env: &Env) -> EirExpr {
        // In SV an unsized fallback can widen the arithmetic in a different
        // arm. Give each arm the declared width before combining the values.
        let arm = |v: &ElabExpr| {
            let raw = if let Some(ty) = self.operand_type(v, env)
                && matches!(ty.type_name(), Some("SInt" | "UInt" | "Bits" | "Bit"))
                && let Some((bits, _)) = self.folded_hardware_value(v, env)
            {
                bits
            } else {
                self.hardware_initializer(v, width, env)
            };
            EirExpr::call("$resize", vec![width.clone(), raw])
        };
        match &value.node {
            ElabExprNode::Group(inner) => self.hardware_initializer(inner, width, env),
            ElabExprNode::Match { expr, arms } => self.elab_match_expr(expr, arms, env, arm),
            ElabExprNode::Select { mode, arms } => self.elab_select_expr(*mode, arms, env, arm),
            _ => self.elab_expr(value, env),
        }
    }

    pub(super) fn operand_type(&self, expr: &ElabExpr, env: &Env) -> Option<MirTypeRef> {
        if let Some(var) = expr.wire_name().and_then(|name| env.var(name)) {
            return Some(var.ty.clone());
        }
        let ty = self.program.expr_type(env.owner?, expr)?;
        self.tir_to_mir_type(ty, expr.span())
            .map(|ty| ty.subst(&env.type_replacements))
    }

    // Hardware lets inline their expressions. Preserve the declared layout
    // and signedness before the new name shadows any previous binding.
    pub(in crate::eir::build) fn let_value(
        &self,
        value: &ElabExpr,
        declared: Option<&MirTypeRef>,
        env: &Env,
    ) -> (EirExpr, MirTypeRef) {
        let code = self.elab_expr(value, env);
        let ty = declared
            .map(|ty| ty.subst(&env.type_replacements))
            .or_else(|| self.operand_type(value, env));
        let Some(ty) = ty else {
            return (
                code,
                MirTypeRef::path_type(vec!["Bit".into()], value.span()),
            );
        };
        // A literal used through a let has no assignment left to size it.
        // A subsequent projection or sign extension needs that width.
        let sized = matches!(code, EirExpr::Zero | EirExpr::HighZ)
            || (ty.type_name() == Some("SInt")
                && matches!(
                    code,
                    EirExpr::Int(_)
                        | EirExpr::Unary {
                            op: crate::eir::EirUnaryOp::Neg,
                            ..
                        }
                ));
        let code = if sized {
            EirExpr::call("$resize", vec![self.width_expr(env.owner, &ty), code])
        } else {
            code
        };
        (code, ty)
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
