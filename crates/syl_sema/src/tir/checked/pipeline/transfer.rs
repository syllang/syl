use super::{Cell, Controls, Register, TirType, flow, unsupported};
use crate::{
    CompileError,
    tir::{BuiltinIntrinsic, BuiltinResolver, TirResetMode, TirResetPolarity},
};
use syl_hir::{
    HirBodyExpr, HirExprNode, HirPortDirection, HirResetMode, HirResetPolarity, LocalId,
    MirSelectMode,
};
use syl_syntax::UnaryOp;

impl<'a> Cell<'a> {
    pub(super) fn transfer(
        &self,
        reg: Register<'a>,
        validity: bool,
        controls: Option<Controls>,
    ) -> Result<&'a HirBodyExpr, CompileError> {
        let update = self
            .direct_next(reg.name)
            .map_err(|s| unsupported(format!("{} needs one unconditional next", reg.name), s))?
            .ok_or_else(|| flow(format!("{} never advances", reg.name), reg.span))?;
        let value = self.resolve(update);
        let Some(controls) = controls else {
            if matches!(value.node, HirExprNode::Select { .. }) {
                return Err(flow(
                    "conditional update in a free-running pipeline",
                    value.span(),
                ));
            }
            return Ok(value);
        };
        let HirExprNode::Select { mode, arms } = &value.node else {
            return Err(flow(
                format!("{} must hold when stalled", reg.name),
                value.span(),
            ));
        };
        let mut remaining = arms.as_slice();
        if let [first, rest @ ..] = remaining
            && self.pin(&first.pattern) == Some(controls.flush)
        {
            if *mode != MirSelectMode::Priority {
                return Err(flow(
                    "flush must have priority over stall",
                    first.pattern.span(),
                ));
            }
            if !self.is_zero(&first.value) && (validity || self.pin(&first.value) != Some(reg.id)) {
                return Err(flow(
                    if validity {
                        "flush must clear the valid register"
                    } else {
                        "explicit payload flush must clear or hold the register"
                    },
                    first.value.span(),
                ));
            }
            remaining = rest;
        } else if validity {
            return Err(flow(
                "flush must clear validity before stall is considered",
                value.span(),
            ));
        }
        let [guarded, fallback] = remaining else {
            return Err(flow(
                "expected one stall condition and a default",
                value.span(),
            ));
        };
        if !matches!(&fallback.pattern.node, HirExprNode::Ident(n) if n == "default") {
            return Err(flow(
                "stall select must end with default",
                fallback.pattern.span(),
            ));
        }
        let guard = self.resolve(&guarded.pattern);
        let (hold, advance) = if self.pin(guard) == Some(controls.stall) {
            (&guarded.value, &fallback.value)
        } else if let HirExprNode::Unary {
            op: UnaryOp::NotWord,
            expr,
        } = &guard.node
            && self.pin(expr) == Some(controls.stall)
        {
            (&fallback.value, &guarded.value)
        } else {
            return Err(flow(
                format!("{} must use the declared stall input", reg.name),
                guard.span(),
            ));
        };
        if self.pin(hold) != Some(reg.id) {
            return Err(flow(
                format!("{} must retain its own value on stall", reg.name),
                hold.span(),
            ));
        }
        Ok(advance)
    }

    fn pin(&self, expr: &'a HirBodyExpr) -> Option<LocalId> {
        let mut id = self.local(self.resolve(expr))?;
        for _ in 0..=self.wires.len() {
            let Some(wire) = self.wires.get(&id) else {
                return Some(id);
            };
            id = self.local(self.resolve((*wire).ok()?))?;
        }
        None
    }

    fn is_zero(&self, value: &'a HirBodyExpr) -> bool {
        match &self.resolve(value).node {
            HirExprNode::Int(0) => true,
            HirExprNode::Call { callee, args } if args.is_empty() => {
                BuiltinResolver::new(self.context.hir, Some(self.owner)).resolve_call_callee(callee)
                    == Some(BuiltinIntrinsic::Zero)
            }
            _ => false,
        }
    }

    pub(super) fn check_controls(
        &self,
        payload: &[Register<'a>],
        valid: &[Register<'a>],
    ) -> Result<(LocalId, LocalId), CompileError> {
        let mut shared = None;
        for (regs, validity) in [(payload, false), (valid, true)] {
            for reg in regs {
                let reset = reg.reset.ok_or_else(|| {
                    flow(
                        format!("{} needs the shared pipeline reset", reg.name),
                        reg.span,
                    )
                })?;
                let pin = self.reset_pin(reset)?;
                if validity && !self.is_zero(&reset.value) {
                    return Err(flow(
                        "reset must clear every valid register",
                        reset.value.span(),
                    ));
                }
                if shared.is_some_and(|previous| previous != pin) {
                    return Err(flow(
                        "all stages need the same reset and polarity",
                        reset.span,
                    ));
                }
                shared = Some(pin);
            }
        }
        let Some(reset) = shared else {
            return Err(unsupported("missing registered stages", self.item.span));
        };
        let Some(TirType::Reset { domain, .. }) = self.ty(reset) else {
            return Err(unsupported("missing reset domain", self.item.span));
        };
        let clock = self
            .unique_input(
                |ty| matches!(ty, TirType::Clock{domain: d} if domain.is_none() || domain == d),
            )
            .ok_or_else(|| {
                flow(
                    "expected one matching clock input for the reset domain",
                    self.item.span,
                )
            })?;
        Ok((clock, reset))
    }

    fn reset_pin(&self, reset: &'a syl_hir::HirRegReset) -> Result<LocalId, CompileError> {
        let pin = match &reset.domain {
            Some(expr) => self.pin(expr),
            None => self.unique_input(|ty| matches!(ty, TirType::Reset { .. })),
        }
        .filter(|id| {
            self.item
                .params
                .iter()
                .any(|port| port.direction == HirPortDirection::In && port.id == Some(*id))
        })
        .ok_or_else(|| unsupported("expected a direct reset input", reset.span))?;
        let Some(TirType::Reset { mode, polarity, .. }) = self.ty(pin) else {
            return Err(unsupported("expected a reset input", reset.span));
        };
        if reset
            .mode
            .is_some_and(|m| matches!(m, HirResetMode::Async) != (*mode == TirResetMode::Async))
            || reset.polarity.is_some_and(|p| {
                matches!(p, HirResetPolarity::ActiveLow)
                    != (*polarity == TirResetPolarity::ActiveLow)
            })
        {
            return Err(flow(
                "register reset qualifier conflicts with the shared reset input",
                reset.span,
            ));
        }
        Ok(pin)
    }

    fn unique_input(&self, accepts: impl Fn(&TirType) -> bool) -> Option<LocalId> {
        let mut ids = self
            .item
            .params
            .iter()
            .filter(|p| p.direction == HirPortDirection::In)
            .filter_map(|p| p.id)
            .filter(|id| self.ty(*id).is_some_and(&accepts));
        let id = ids.next()?;
        ids.next().is_none().then_some(id)
    }
}
