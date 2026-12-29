use crate::{
    CompileError, EirError, const_eval::ConstValue, eir::EirExpr, eir::EirItem, mir::MirTypeRef,
    program::ElabExprNode,
};

use super::{EirBuilder, Env, ForEmit, place_emit::NamedExprPlaceEmit};

impl<'a, C> EirBuilder<'a, C>
where
    C: crate::const_eval::ConstValueElaborator + ?Sized,
{
    pub(super) fn emit_for(
        &self,
        request: ForEmit<'_>,
        env: &mut Env,
    ) -> Result<Vec<EirItem>, CompileError> {
        let ElabExprNode::Range { start, end } = &request.range_expr.node else {
            return Err(CompileError::lowering_at(
                EirError::InvalidElaborationExpression,
                request.range_expr.span(),
            ));
        };
        let start_value = self.elab_require_const_nat(start, env, "for range start")?;
        let end_value = self.elab_require_const_nat(end, env, "for range end")?;
        let (start_int, end_int) = match (start_value, end_value) {
            (ConstValue::Nat(start), ConstValue::Nat(end)) if start >= end => return Ok(Vec::new()),
            (ConstValue::Nat(start), ConstValue::Nat(end)) => (Some(start), Some(end)),
            _ => (None, None),
        };
        if let (Some(start), Some(end)) = (start_int, end_int) {
            return self.emit_static_for(request, env, start, end);
        }
        self.emit_symbolic_for(request, env, start, end)
    }

    fn emit_static_for(
        &self,
        request: ForEmit<'_>,
        env: &mut Env,
        start: u64,
        end: u64,
    ) -> Result<Vec<EirItem>, CompileError> {
        let mut items = Vec::new();
        let label = env.unrolled_label(&format!("gen_{}", request.name));
        for value in start..end {
            // Sibling iterations share the enclosing variables, never the
            // preceding iteration's declarations or shadowed bindings.
            let mut loop_env = env.clone();
            loop_env.unrolled = true;
            let prefix = format!("{label}_{value}");
            loop_env.prefix = Some(self.sanitize(&prefix));
            loop_env.insert(
                request.name,
                EirExpr::Int(value),
                MirTypeRef::path_type(vec!["nat".to_string()], request.range_expr.span()),
            );
            loop_env.expr_place_prefix = Some(prefix);
            items.extend(self.emit_for_body(&request, &mut loop_env, &value.to_string(), false)?);
            if !env.software_declarations.is_empty() {
                self.sync_visible_software_locals(&loop_env, env);
            }
        }
        Ok(items)
    }

    fn emit_symbolic_for(
        &self,
        request: ForEmit<'_>,
        env: &mut Env,
        start: &crate::program::ElabExpr,
        end: &crate::program::ElabExpr,
    ) -> Result<Vec<EirItem>, CompileError> {
        let index = env.generate_label(request.name);
        let mut loop_env = env.clone();
        // A local inside the loop may have the physical spelling chosen
        // for the genvar. Keep its references distinct in every branch.
        loop_env.reserve_physical_name(&index);
        loop_env.declare_static_name(&index);
        loop_env.insert(
            request.name,
            EirExpr::ident(&index),
            MirTypeRef::path_type(vec!["nat".to_string()], request.range_expr.span()),
        );
        let label = env.generate_label(&format!("gen_{}", request.name));
        loop_env.expr_place_prefix = Some(format!("{label}_{index}"));
        loop_env.deferred_guards = true;
        let body_items = self.emit_for_body(&request, &mut loop_env, &index, true)?;
        self.check_symbolic_loop_mutations(&loop_env, env, request.range_expr.span())?;
        Ok(vec![EirItem::SymbolicStaticFor {
            source_index: request.name.into(),
            index,
            start: self.elab_expr(start, env),
            end: self.elab_expr(end, env),
            label,
            items: body_items,
            origin: env.origin(request.span),
        }])
    }

    fn emit_for_body(
        &self,
        request: &ForEmit<'_>,
        env: &mut Env,
        index: &str,
        symbolic: bool,
    ) -> Result<Vec<EirItem>, CompileError> {
        // Keep generated bindings such as slots[j_0] in the source origin.
        // Local declarations, inline temporaries and result connections must
        // all see the same legal physical prefix.
        if request.binding.is_some()
            && let Some(prefix) = &env.prefix
        {
            let candidate = if symbolic {
                self.sanitize(&format!("{prefix}[{index}]"))
            } else {
                prefix.clone()
            };
            env.prefix = Some(env.generated_binding(candidate, request.span));
        }
        let mut filtered = request.body.clone();
        // Only a placed result needs an indexed instance name. Ordinary
        // tails, including compile_error, follow normal statement lowering.
        let tail = filtered
            .tail
            .take_if(|expr| matches!(expr.node, ElabExprNode::Place { .. }));
        let mut items = self.emit_body(&filtered, env)?;
        if let Some(tail) = tail
            && let ElabExprNode::Place {
                callee,
                args,
                inplace,
            } = &tail.node
        {
            let inst_name = env
                .prefix
                .clone()
                .unwrap_or_else(|| format!("place_{index}"));
            let element = request.binding.map(|name| format!("{name}[{index}]"));
            items.extend(self.emit_named_expr_place(
                NamedExprPlaceEmit {
                    source_name: element.as_deref(),
                    inst_name: &inst_name,
                    callee,
                    args,
                    inplace: *inplace,
                    span: tail.span(),
                },
                env,
            )?);
        }
        Ok(items)
    }
}
