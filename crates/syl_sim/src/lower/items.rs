use super::{Generate, Lower, Scope};
use crate::{
    constant::{Result, dimension, eval, invalid},
    design::*,
};
use syl_hw::{HwBinaryOp, HwExpr, HwItem, HwOrigin, HwResetPolarity, HwUnaryOp, ParametricHwItem};

impl Lower<'_> {
    pub(super) fn block(&mut self, items: &[ParametricHwItem], scope: &mut Scope) -> Result<()> {
        // Predeclare all nets in this lexical scope. Next-state and instance
        // connections can reference a wire declared later in source order.
        for item in items {
            let ParametricHwItem::Core { item, origin } = item else {
                continue;
            };
            match item {
                HwItem::StaticParam { name, value } => {
                    scope
                        .params
                        .insert(name.clone(), ParamValue::Nat(eval(value, &scope.params)?));
                }
                HwItem::SignalDecl { width, name }
                | HwItem::StorageDecl { width, name }
                | HwItem::ControlSignalDecl { width, name, .. } => {
                    let signal = self.declare(
                        scope,
                        name,
                        dimension(width, &scope.params)?,
                        scope.source(name, origin),
                    )?;
                    if let HwItem::ControlSignalDecl { domain, .. } = item {
                        self.domain(signal, domain, None)?;
                    }
                }
                HwItem::MemoryDecl {
                    init,
                    init_file,
                    name,
                    elem_width,
                    depth,
                } => {
                    let id = MemId(self.design.memories.len());
                    scope.declare(name, "memory")?;
                    scope.memories.insert(name.clone(), id);
                    let width = dimension(elem_width, &scope.params)?;
                    let depth = dimension(depth, &scope.params)?;
                    if !init.is_empty() && init.len() != depth as usize {
                        return invalid("initializer length must equal memory depth");
                    }
                    let mut mem = SimMem {
                        init_file: init_file.clone(),
                        initial: init
                            .iter()
                            .enumerate()
                            .map(|(i, n)| (i as u32, crate::Value::from_u128(width, *n)))
                            .collect(),
                        source: scope.source(name, origin),
                        width,
                        depth,
                        writes: vec![],
                        sync_reads: vec![],
                        comb_reads: vec![],
                    };
                    if let Some(path) = init_file {
                        let contents = std::fs::read_to_string(path)
                            .map_err(|e| SimError::Invalid(format!("cannot read {path}: {e}")))?;
                        mem.initial = mem.parse_hex(&contents).map_err(SimError::Invalid)?;
                    }
                    self.design.memories.push(mem);
                }
                _ => {}
            }
        }
        for item in items {
            match item {
                ParametricHwItem::Core { item, origin } => self.core(item, origin, scope)?,
                ParametricHwItem::StaticIf {
                    cond,
                    label,
                    then_items,
                    else_items,
                    ..
                } => {
                    let then_branch = eval(cond, &scope.params)? != 0;
                    let mut nested = scope.nested(
                        Generate {
                            label: label.clone(),
                            iteration: None,
                        },
                        || GenerateScope::Conditional {
                            label: label.clone(),
                            then_branch,
                        },
                    );
                    self.block(
                        if then_branch { then_items } else { else_items },
                        &mut nested,
                    )?;
                }
                ParametricHwItem::StaticFor {
                    index,
                    start,
                    end,
                    label,
                    items,
                    ..
                } => {
                    for i in eval(start, &scope.params)?..eval(end, &scope.params)? {
                        let mut nested = scope.nested(
                            Generate {
                                label: format!("{label}[{i}]"),
                                iteration: Some((index.clone(), i)),
                            },
                            || GenerateScope::Iteration {
                                label: label.clone(),
                                variable: index.clone(),
                                index: i,
                            },
                        );
                        nested.params.insert(index.clone(), ParamValue::Nat(i));
                        self.block(items, &mut nested)?;
                    }
                }
                _ => return invalid("unrecognized generated item"),
            }
        }
        Ok(())
    }

    fn core(&mut self, item: &HwItem, origin: &HwOrigin, scope: &Scope) -> Result<()> {
        match item {
            HwItem::StaticParam { .. }
            | HwItem::SignalDecl { .. }
            | HwItem::ControlSignalDecl { .. }
            | HwItem::StorageDecl { .. }
            | HwItem::MemoryDecl { .. } => {}
            HwItem::ContinuousDrive { lhs, rhs } => {
                let target = self.expression(lhs, scope)?.as_target()?.clone();
                let value = self.expression(rhs, scope)?;
                self.design.comb.push(CombAssign {
                    target,
                    value,
                    span: syl_span::Span::new_in(
                        origin.source(),
                        origin.span_start(),
                        origin.span_end(),
                    ),
                });
            }
            HwItem::Instance(inst) => self.child(inst, origin, scope)?,
            HwItem::ClockedStorage {
                clock,
                target,
                reset,
                next,
            } => {
                let signal = self.expression(target, scope)?.signal()?;
                let clock = self.clock(clock, scope)?;
                let reset = reset
                    .as_ref()
                    .map(|r| {
                        let signal = self.expression(r.condition(), scope)?.signal()?;
                        let id = *self.resets.get(&signal).ok_or_else(|| {
                            SimError::Invalid(format!("unknown reset in {}", scope.path))
                        })?;
                        let domain = &self.design.resets[id.0];
                        if domain.mode != r.mode() || domain.polarity != r.polarity() {
                            return invalid("register and port reset type disagree");
                        }
                        Ok((id, self.expression(r.value(), scope)?))
                    })
                    .transpose()?;
                let next = self.expression(next, scope)?;
                let state = self.design.signal(signal);
                self.design.regs.push(SimReg {
                    source: state.source.clone(),
                    width: state.width,
                    signal,
                    clock,
                    reset,
                    next,
                    next_span: syl_span::Span::new_in(
                        origin.source(),
                        origin.span_start(),
                        origin.span_end(),
                    ),
                });
            }
            HwItem::MemoryWrite {
                mask,
                clock,
                memory,
                enable,
                addr,
                data,
            } => {
                let mask = if let Some((e, n, _)) = mask {
                    let width = self.design.memories[scope.memory(memory)?.0].width;
                    let n = dimension(n, &scope.params)?;
                    if n > width || !width.is_multiple_of(n) {
                        return invalid("invalid write mask lane count");
                    }
                    Some((self.expression(e, scope)?, n))
                } else {
                    None
                };
                let port = MemWritePort {
                    mask,
                    clock: self.clock(clock, scope)?,
                    enable: self.expression(enable, scope)?,
                    address: self.expression(addr, scope)?,
                    data: self.expression(data, scope)?,
                };
                self.design.memories[scope.memory(memory)?.0]
                    .writes
                    .push(port);
            }
            HwItem::MemorySyncRead {
                clock,
                memory,
                enable,
                addr,
                target,
            } => {
                let port = MemSyncReadPort {
                    clock: self.clock(clock, scope)?,
                    enable: self.expression(enable, scope)?,
                    address: self.expression(addr, scope)?,
                    target: self.expression(target, scope)?.as_target()?.clone(),
                };
                self.design.memories[scope.memory(memory)?.0]
                    .sync_reads
                    .push(port);
            }
            HwItem::ClockedAssert {
                clock,
                trigger,
                message,
            } => {
                let clock = self.clock(clock, scope)?;
                let (reset_mask, condition) = self.assertion(trigger, scope)?;
                let message = self.message(message, scope)?;
                let name = format!("assert[{}]", self.design.assertions.len());
                self.design.assertions.push(SimAssert {
                    source: scope.source(&name, origin),
                    clock,
                    reset_mask,
                    condition,
                    message,
                });
            }
            HwItem::ClockedLog {
                clock,
                trigger,
                message,
            } => {
                let clock = self.clock(clock, scope)?;
                let trigger = self.expression(trigger, scope)?;
                let message = self.message(message, scope)?;
                let source = scope.binding("", origin);
                self.design.logs.push(SimLog {
                    source,
                    clock,
                    trigger,
                    message,
                });
            }
            HwItem::InitialError { message } => {
                return invalid(format!("{}: {}", scope.path, string(message)?));
            }
            _ => return invalid(format!("unsupported item in {}: {item:?}", scope.path)),
        }
        Ok(())
    }

    fn message(
        &mut self,
        pieces: &[syl_hw::FormatPiece<HwExpr>],
        scope: &Scope,
    ) -> Result<Vec<syl_hw::FormatPiece<SimExpr, u32>>> {
        pieces
            .iter()
            .map(|p| {
                p.try_map(
                    |expr| self.expression(expr, scope),
                    |width| dimension(width, &scope.params),
                )
            })
            .collect()
    }

    fn clock(&mut self, e: &HwExpr, scope: &Scope) -> Result<DomainId> {
        let signal = self.expression(e, scope)?.signal()?;
        self.clocks.get(&signal).copied().ok_or_else(|| {
            SimError::Invalid(format!(
                "unknown clock {}",
                self.design.signal(signal).source.path
            ))
        })
    }

    fn assertion(&mut self, trigger: &HwExpr, scope: &Scope) -> Result<(Option<ResetId>, SimExpr)> {
        // EIR emits !condition, optionally ANDed with reset deasserted.
        let (mask, failure) = if let HwExpr::Binary {
            op: HwBinaryOp::BitAnd,
            left,
            right,
        } = trigger
        {
            let (reset, polarity) = match &**left {
                HwExpr::Unary {
                    op: HwUnaryOp::Not,
                    expr,
                } => (&**expr, HwResetPolarity::ActiveHigh),
                other => (other, HwResetPolarity::ActiveLow),
            };
            let signal = self.expression(reset, scope)?.signal()?;
            let id = self
                .resets
                .get(&signal)
                .copied()
                .filter(|id| self.design.resets[id.0].polarity == polarity)
                .ok_or_else(|| {
                    SimError::Invalid(format!("invalid assertion reset in {}", scope.path))
                })?;
            (Some(id), &**right)
        } else {
            (None, trigger)
        };
        let HwExpr::Unary {
            op: HwUnaryOp::Not,
            expr,
        } = failure
        else {
            return invalid("expected negated assertion condition");
        };
        Ok((mask, self.expression(expr, scope)?))
    }
}

fn string(expr: &HwExpr) -> Result<&str> {
    match expr {
        HwExpr::Str(s) => Ok(s),
        _ => invalid("expected a string message"),
    }
}
