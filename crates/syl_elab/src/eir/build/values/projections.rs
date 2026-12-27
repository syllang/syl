//! Lower interface fields and nested packed projections with their declared types.
use super::{EirBuilder, Env};
use crate::{
    const_eval::ConstValue,
    eir::{EirBinaryOp, EirBound, EirExpr},
    program::{ElabExpr, ElabExprNode},
};
use syl_hir::DefId;

impl<C: crate::const_eval::ConstValueElaborator + ?Sized> EirBuilder<'_, C> {
    pub(super) fn elab_field_expr(&self, base: &ElabExpr, field: &str, env: &Env) -> EirExpr {
        if let Some(owner) = env.owner
            && let Some(value) = self.program.enum_variant_field_value(owner, base, field)
        {
            return EirExpr::Int(value);
        }
        if let Some(expr) = self.resolved_view_field(base, field, env) {
            return expr;
        }
        let base_code = self.elab_expr(base, env);
        // A projected field can itself be a packed bundle. Its expression
        // has a type, but a slice of the parent is not a variable name.
        if let Some(ty) = self.operand_type(base, env)
            && let Some(expr) = self.bundle_field_ref(env.owner, &base_code, &ty, field)
        {
            return expr;
        }
        // Elaboration-only struct fields can have independent bindings.
        if let Some(name) = base.wire_name()
            && let Some(var) = env.var(&format!("{name}.{field}"))
        {
            return var.code.clone();
        }
        let base_key = base_code.fact_key();
        if let Some(var) = env.var(&format!("{base_key}.{field}")) {
            return var.code.clone();
        }
        EirExpr::unsupported(format!("unresolved field {field}"))
    }

    pub(in crate::eir::build) fn elab_actual_view_field(
        &self,
        actual: &ElabExpr,
        field: &str,
        env: &Env,
    ) -> EirExpr {
        self.resolved_view_field(actual, field, env)
            .unwrap_or_else(|| EirExpr::unsupported(format!("unresolved view field {field}")))
    }

    fn resolved_view_field(&self, actual: &ElabExpr, field: &str, env: &Env) -> Option<EirExpr> {
        let (name, index) = match &actual.node {
            ElabExprNode::Group(inner) => return self.resolved_view_field(inner, field, env),
            ElabExprNode::Index { base, index } => (base.wire_name()?, Some(index)),
            _ => (actual.wire_name()?, None),
        };
        self.view_field_projection(name, index.map(|i| self.elab_expr(i, env)), field, env)
    }

    pub(in crate::eir::build) fn view_field_projection(
        &self,
        name: &str,
        index: Option<EirExpr>,
        field: &str,
        env: &Env,
    ) -> Option<EirExpr> {
        let var = env.var(name)?;
        let view = match index {
            Some(_) => var.ty.array()?.1,
            None => &var.ty,
        };
        let ty = self.view_field_type(env.owner, view, field)?;
        // An inline binding may name a slice of a flattened field. Reuse
        // that expression instead of appending a suffix to the slice text.
        let port = env
            .var(&format!("{name}.{field}"))
            .map(|field| field.code.clone())
            .unwrap_or_else(|| EirExpr::ident(format!("{}_{}", var.code.fact_key(), field)));
        let Some(index) = index else {
            return Some(port);
        };
        Some(self.array_index_expr(port, index, Some(self.width_bound(env.owner, &ty))))
    }

    pub(in crate::eir::build) fn view_field_type(
        &self,
        owner: Option<DefId>,
        ty: &crate::mir::MirTypeRef,
        field: &str,
    ) -> Option<crate::mir::MirTypeRef> {
        if let Some((len, elem)) = ty.array() {
            let field_ty = self.view_field_type(owner, elem, field)?;
            return Some(field_ty.with_array_len(len.clone(), ty.span()));
        }
        let (base, _) = ty.view_select()?;
        let interface = self.interface_for_type(owner, base)?;
        let field_decl = interface.fields.iter().find(|decl| decl.name == field)?;
        Some(self.subst_field_type(owner, base, &field_decl.ty))
    }

    pub(in crate::eir::build) fn elab_index_expr(
        &self,
        mut base: &ElabExpr,
        index: &ElabExpr,
        env: &Env,
    ) -> EirExpr {
        // Parentheses preserve whether the base is an unpacked memory.
        while let ElabExprNode::Group(inner) = &base.node {
            base = inner;
        }
        let base_code = self.elab_expr(base, env);
        if let ElabExprNode::Range { start, end } = &index.node {
            let base_code = self.index_source(base_code, None, env, || {
                (self.operand_type(base, env), None)
            });
            let bound = |e| {
                let v = if let Ok(ConstValue::Nat(n)) = self.elab_const_value(e, env) {
                    EirExpr::Int(n)
                } else {
                    self.elab_expr(e, env)
                };
                EirBound::new(v.fact_key(), v)
            };
            return EirExpr::slice(base_code, bound(start), bound(end));
        }
        if let ElabExprNode::Ident(name) = &base.node
            && env.var(name).is_some_and(|v| v.is_memory)
        {
            let address = self.elab_expr(index, env);
            self.check_expanded_bound(
                self.memory_depth(&base_code, env).map(|n| (n, 1)),
                &address,
                index.span(),
                env,
            );
            return EirExpr::index(base_code, address);
        }
        let index_code = self.elab_expr(index, env);
        let base_code = self.index_source(base_code, Some(&index_code), env, || {
            (self.operand_type(base, env), self.operand_type(index, env))
        });
        let element = base
            .wire_name()
            .and_then(|name| env.var(name))
            .and_then(|v| v.ty.array().map(|(_, elem)| elem.clone()))
            .or_else(|| {
                let crate::tir::TirType::Array { elem, .. } =
                    self.program.expr_type(env.owner?, base)?
                else {
                    return None;
                };
                Some(
                    self.tir_to_mir_type(elem, base.span())?
                        .subst(&env.type_replacements),
                )
            });
        if let Some(elem) = element {
            return self.array_index_expr(
                base_code,
                index_code,
                Some(self.width_bound(env.owner, &elem)),
            );
        }
        if let EirExpr::Int(bit) = index_code
            && let Some(projected) = self.project_bit(&base_code, bit, env)
        {
            return projected;
        }
        EirExpr::index(base_code, index_code)
    }

    pub(in crate::eir::build) fn array_index_expr(
        &self,
        base: EirExpr,
        index: EirExpr,
        width: Option<EirBound>,
    ) -> EirExpr {
        match width {
            Some(width) if !width.is_one() => EirExpr::indexed_part_select(base, index, width),
            _ => EirExpr::index(base, index),
        }
    }

    pub(in crate::eir::build) fn bundle_field_ref(
        &self,
        owner: Option<DefId>,
        base: &EirExpr,
        ty: &crate::mir::MirTypeRef,
        field: &str,
    ) -> Option<EirExpr> {
        let sized;
        let base = if Self::needs_fill_context(base) {
            sized = EirExpr::call("$resize", vec![self.width_expr(owner, ty), base.clone()]);
            &sized
        } else {
            base
        };
        if ty.array().is_some() {
            return None;
        }
        let bundle = self.bundle_for_type(owner, ty)?;
        // Compose offsets so nested fields are a single legal part-select
        // on both sides of an assignment.
        let (base, mut low) = match base {
            EirExpr::Slice { value, low, .. } => (value.as_ref(), low.clone()),
            _ => (base, EirBound::new("0", EirExpr::Int(0))),
        };
        for decl in bundle.fields.iter().rev() {
            let width = self.width_bound(owner, &self.subst_field_type(owner, ty, &decl.ty));
            let high = EirBound::new(
                format!("({}) + ({}) - 1", low.source(), width.source()),
                EirExpr::binary(
                    EirBinaryOp::Sub,
                    EirExpr::binary(EirBinaryOp::Add, low.expr().clone(), width.expr().clone()),
                    EirExpr::Int(1),
                ),
            );
            if decl.name == field {
                return Some(EirExpr::slice(base.clone(), high, low));
            }
            low = EirBound::new(
                format!("({}) + ({})", low.source(), width.source()),
                EirExpr::binary(EirBinaryOp::Add, low.expr().clone(), width.expr().clone()),
            );
        }
        None
    }
}
