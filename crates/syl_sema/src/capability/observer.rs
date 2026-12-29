use super::*;
use crate::{capability::model::DriveFacts, hir::resolve::HirResolution};
use std::collections::{BTreeMap, BTreeSet};

/// A signature alone cannot rule out external effects. Propagate opaque
/// implementations to their callers, including through generic wrappers.
pub(super) fn opaque_hierarchies(hir: &HirDesign) -> BTreeSet<DefId> {
    let mut callers = BTreeMap::<DefId, Vec<DefId>>::new();
    let mut opaque = BTreeSet::new();
    for (def, callable) in hir.callables() {
        if callable
            .callable_item()
            .is_none_or(|cell| cell.body.span.start == cell.body.span.end)
        {
            opaque.insert(*def);
        }
    }
    if opaque.is_empty() {
        return opaque;
    }
    for expr in hir.exprs() {
        if let Some(HirResolution::Def(callee)) = hir.expr_resolutions().get(&expr.id) {
            callers.entry(*callee).or_default().push(expr.owner);
        }
    }
    let mut pending: Vec<_> = opaque.iter().copied().collect();
    while let Some(def) = pending.pop() {
        for &caller in callers.get(&def).into_iter().flatten() {
            if opaque.insert(caller) {
                pending.push(caller);
            }
        }
    }
    opaque
}

impl CapabilityChecker<'_> {
    /// The extra permission exists only at a view connection to a fully
    /// checked, input-only Syl cell. A writable view can hide behind an
    /// `in` parameter, so inspect every view's field directions as well.
    pub(super) fn is_observer(&self, def: DefId) -> Result<bool, CompileError> {
        let Some(item) = self
            .ctx
            .callable_by_def(def)
            .and_then(|cell| cell.callable_item())
        else {
            return Ok(false);
        };
        if self.opaque.contains(&def) || item.result.is_some() {
            return Ok(false);
        }
        for param in &item.params {
            if !matches!(param.direction, HirPortDirection::In)
                || self
                    .view_caps(def, &param.ty, EndpointSide::Local)?
                    .is_some_and(|caps| !caps.drivable.is_empty())
            {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Wiring is independent of source order. Only unconditional connections
    /// are visible outside a branch. A loop can have zero iterations, so its
    /// connections are available inside that iteration's scope only.
    pub(super) fn block_drives(
        &self,
        owner: DefId,
        block: &HirBlock,
    ) -> Result<DriveFacts, CompileError> {
        let mut drives = DriveFacts::default();
        for stmt in &block.stmts {
            match stmt {
                HirStmt::Drive { target, .. } => {
                    if let PlaceResolution::Place(place) = self.ctx.resolve_place(owner, target) {
                        drives.mark_local(&place);
                    }
                }
                HirStmt::ElabIf {
                    cond,
                    then_block,
                    else_block,
                    ..
                } => {
                    let then_drives = self.block_drives(owner, then_block)?;
                    let else_drives = else_block
                        .as_ref()
                        .map(|block| self.block_drives(owner, block))
                        .transpose()?
                        .unwrap_or_default();
                    drives.extend(match cond.node {
                        HirExprNode::Bool(true) => then_drives,
                        HirExprNode::Bool(false) => else_drives,
                        _ => then_drives.common(else_drives),
                    });
                }
                HirStmt::Expr(value)
                | HirStmt::Signal {
                    value: Some(value), ..
                }
                | HirStmt::Let {
                    value: Some(value), ..
                } => {
                    self.placement_drives(owner, value, &mut drives)?;
                }
                _ => {}
            }
        }
        if let Some(tail) = &block.tail {
            self.placement_drives(owner, tail, &mut drives)?;
        }
        Ok(drives)
    }

    fn placement_drives(
        &self,
        owner: DefId,
        expr: &HirBodyExpr,
        drives: &mut DriveFacts,
    ) -> Result<(), CompileError> {
        let HirExprNode::Place { callee, args, .. } = &expr.node else {
            return Ok(());
        };
        let Some(resolved) = CallableResolver::new(self.ctx).resolve_callee(owner, callee) else {
            return Ok(());
        };
        let mut binder = ActualFormalBinder::new(resolved.callable.params());
        for arg in args {
            let param = binder.resolve(&resolved.name, arg.name.as_deref(), arg.span())?;
            let PlaceResolution::Place(place) = self.ctx.resolve_place(owner, &arg.value) else {
                continue;
            };
            if let Some(caps) = self.view_caps(resolved.def, &param.ty, EndpointSide::Local)? {
                for field in caps.drivable.difference(&caps.readable) {
                    drives.mark_connected(&place.field_place(field));
                }
            } else if matches!(param.direction, HirPortDirection::Out) {
                drives.mark_connected(&place);
            }
        }
        Ok(())
    }
}
