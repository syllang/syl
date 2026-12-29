use super::{
    EirBuilder, Env, IfEmit,
    next::{Branch, Updates},
};
use crate::{
    CompileError,
    eir::EirItem,
    program::{ElabExpr, ElabExprNode},
};

impl<C: crate::const_eval::ConstValueElaborator + ?Sized> EirBuilder<'_, C> {
    pub(super) fn emit_if(
        &self,
        request: IfEmit<'_>,
        env: &mut Env,
        updates: &mut Updates,
    ) -> Result<Vec<EirItem>, CompileError> {
        let resolved_cond = if let Some(value) = Self::local_const_bool(request.cond, env) {
            Some(value)
        } else {
            self.elab_const_bool(request.cond, env)?
        };
        let selected = if resolved_cond.is_none() && env.unrolled {
            self.decisive_right_operand(request.cond, env)?
        } else {
            resolved_cond
        };
        if let Some(take_then) = selected {
            let mut items = Vec::new();
            if resolved_cond.is_none() {
                // The right operand determines the branch, but evaluating the
                // left operand can still fail for a concrete parameter value.
                // Retain its check without creating any inactive drivers.
                items.push(EirItem::SymbolicStaticIf {
                    cond: self.symbolic_const_condition_expr(request.cond, env)?,
                    label: env.generate_label("gen_if"),
                    then_items: Vec::new(),
                    else_items: Vec::new(),
                    origin: env.origin(request.span),
                });
            }
            let block = if take_then {
                Some(request.then_block)
            } else {
                request.else_block
            };
            if let Some(block) = block {
                let mut child = env.clone();
                items.extend(self.emit_block(block, &mut child, updates)?);
                env.reserve_flattened(&child);
                self.sync_visible_software_locals(&child, env);
            }
            return Ok(items);
        }
        let mut then_env = env.clone();
        let mut yes = Branch::default();
        let mut no = Branch::default();
        then_env.deferred_guards = true;
        yes.items = self.emit_block(request.then_block, &mut then_env, &mut yes.updates)?;
        let else_env = if let Some(block) = request.else_block {
            let mut else_env = env.clone();
            else_env.deferred_guards = true;
            no.items = self.emit_block(block, &mut else_env, &mut no.updates)?;
            Some(else_env)
        } else {
            None
        };
        let symbolic_cond = self.symbolic_const_condition_expr(request.cond, env)?;
        if let Some(else_env) = else_env.as_ref() {
            self.merge_visible_software_locals_between_branches(
                &symbolic_cond,
                &then_env,
                else_env,
                env,
            );
        } else {
            self.merge_visible_software_locals_after_conditional_branch(
                &symbolic_cond,
                &then_env,
                env,
            );
        }
        let mut items = self.export_nexts([&mut yes, &mut no], env, request.span)?;
        updates.merge_if(&symbolic_cond, request.span, (yes.updates, no.updates))?;
        if !yes.items.is_empty() || !no.items.is_empty() {
            items.push(EirItem::SymbolicStaticIf {
                cond: symbolic_cond,
                label: env.generate_label("gen_if"),
                then_items: yes.items,
                else_items: no.items,
                origin: env.origin(request.span),
            });
        }
        Ok(items)
    }

    /// The full expression has already passed const evaluation. A concrete
    /// inner iteration can fix the outcome even when the outer index remains
    /// symbolic, as in `i == 0 && j == 1` for an unrolled `j != 1`.
    fn decisive_right_operand(
        &self,
        mut expr: &ElabExpr,
        env: &Env,
    ) -> Result<Option<bool>, CompileError> {
        use crate::mir::MirBinaryOp::{AndAnd, OrOr};
        while let ElabExprNode::Group(inner) = &expr.node {
            expr = inner;
        }
        let ElabExprNode::Binary {
            op: op @ (AndAnd | OrOr),
            right,
            ..
        } = &expr.node
        else {
            return Ok(None);
        };
        let decisive = *op == OrOr;
        Ok(self.elab_const_bool(right, env)?.filter(|b| *b == decisive))
    }
}
