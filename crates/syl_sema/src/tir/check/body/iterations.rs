//! Validate static control flow and instances with a concrete loop index.
use super::HardwareCheckContext;
use crate::{
    CompileError, ConstEvalError,
    hir::{HirBlock, HirBodyExpr, HirExprNode, HirStmt},
    ir::const_mir::STEP_LIMIT,
    tir::{
        HardwareBlockMode, TypePhaseChecker,
        consts::{TirConstEnv, TirConstKind, TirConstValue},
    },
};
use std::ops::Range;
use syl_hir::LocalId;

// Plain array wiring stays parametric regardless of the number of lanes.
pub(super) fn checks_each_iteration(body: &HirBlock) -> bool {
    has_iteration_effect(body, false)
}

fn has_iteration_effect(body: &HirBlock, conditional: bool) -> bool {
    let needs_check = |expr: &HirBodyExpr| match &expr.node {
        HirExprNode::CompileError { .. } => conditional,
        HirExprNode::Place { callee, .. } => {
            conditional || matches!(callee.node, HirExprNode::GenericApp { .. })
        }
        HirExprNode::For { body, .. } => has_iteration_effect(body, true),
        _ => false,
    };
    body.tail.as_deref().is_some_and(needs_check)
        || body.stmts.iter().any(|stmt| match stmt {
            HirStmt::Expr(expr)
            | HirStmt::Let {
                value: Some(expr), ..
            }
            | HirStmt::Signal {
                value: Some(expr), ..
            } => needs_check(expr),
            HirStmt::ElabIf {
                then_block,
                else_block,
                ..
            } => {
                has_iteration_effect(then_block, true)
                    || else_block
                        .as_ref()
                        .is_some_and(|block| has_iteration_effect(block, true))
            }
            HirStmt::ElabFor { body, .. } => has_iteration_effect(body, true),
            HirStmt::Assign { .. } => true,
            _ => false,
        })
}

impl TypePhaseChecker {
    pub(super) fn check_iterations(
        &mut self,
        id: LocalId,
        indices: Range<u64>,
        body: &HirBlock,
        context: HardwareCheckContext<'_>,
    ) -> Result<TirConstEnv, CompileError> {
        let mut child = Self {
            current_owner: self.current_owner,
            current_owner_span: self.current_owner_span,
            generic_defaults: self.generic_defaults.clone(),
            type_table: self.type_table.clone(),
            binding_kinds: self.binding_kinds.clone(),
            binding_types: self.binding_types.clone(),
            enum_variant_values: self.enum_variant_values.clone(),
            specialized_types: self.specialized_types.clone(),
            remaining_iterations: if self.pending_specializations.is_some() {
                self.remaining_iterations
            } else {
                STEP_LIMIT
            },
            pending_specializations: Some(Vec::new()),
            ..Self::new(self.hir.clone())
        };
        let mut env = context.env.clone();
        let prior = context.errors.len();
        for index in indices {
            child.remaining_iterations =
                child.remaining_iterations.checked_sub(1).ok_or_else(|| {
                    CompileError::lowering_at(
                        ConstEvalError::StepLimitExceeded { limit: STEP_LIMIT },
                        body.span,
                    )
                })?;
            child.local_nats.clone_from(&self.local_nats);
            child.local_bools.clone_from(&self.local_bools);
            child.local_widths.clone_from(&self.local_widths);
            child.expr_types.clear();
            child.local_nats.insert(id, index);
            let lane =
                env.with_local_binding(id, TirConstKind::Nat, Some(TirConstValue::Nat(index)));
            let nested = child.check_hardware_block(
                body,
                &lane,
                HardwareBlockMode::Normal,
                context.errors,
            )?;
            env = env.apply_visible_mutations_from(&nested);
            if context.errors.len() != prior {
                break;
            }
        }
        self.remaining_iterations = child.remaining_iterations;
        let calls = child.pending_specializations.unwrap_or_default();
        if let Some(pending) = &mut self.pending_specializations {
            pending.extend(calls);
        } else if !calls.is_empty() {
            Self::record_recoverable(context.errors, self.check_instantiations(calls));
        }
        Ok(env)
    }
}
