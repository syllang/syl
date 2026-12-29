//! Recover packed intervals directly from HWIR. A runtime address is itself a
//! read and keeps the addressed net conservative. Arithmetic can mix all bits.
use super::{Builder, HardwareError, Result, Scope, eval};
use crate::hardware::{BitRange, Role, SignalKind, graph::Endpoint};
use std::collections::BTreeSet;
use syl_elab::specialization::{Bindings, dimension, number};
use syl_hw::{HwBinaryOp, HwExpr, HwUnaryOp};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Read {
    pub endpoint: Endpoint,
    pub role: Role,
    pub aligned: bool,
}

#[derive(Default, Clone, Copy)]
struct Projection {
    part: Option<BitRange>,
    dynamic: bool,
}

impl Projection {
    fn apply(self, range: BitRange) -> Result<BitRange> {
        let mut bits = match self.part {
            Some(part) => range.project(part)?,
            None => range,
        };
        bits.dynamic |= self.dynamic;
        Ok(bits)
    }

    fn through(self, range: BitRange) -> Result<Self> {
        Ok(Self {
            part: Some(self.apply(range)?),
            dynamic: self.dynamic,
        })
    }
}

fn index_range(expr: &HwExpr, offset: u64, params: &Bindings) -> Result<BitRange> {
    let width = match expr {
        HwExpr::IndexedPartSelect { width, .. } => {
            dimension(width, params).map_err(HardwareError::InvalidDesign)?
        }
        _ => 1,
    };
    let invalid = || {
        HardwareError::InvalidDesign(format!(
            "index {offset} overflows for {}-bit elements",
            width
        ))
    };
    let low = u32::try_from(offset)
        .ok()
        .and_then(|i| i.checked_mul(width))
        .ok_or_else(invalid)?;
    let high = low.checked_add(width - 1).ok_or_else(invalid)?;
    Ok(BitRange {
        low,
        high,
        dynamic: false,
    })
}

fn slice_range(low: &str, high: &str, params: &Bindings) -> Result<BitRange> {
    let bound = |value| {
        let n = number(value, params).map_err(HardwareError::InvalidDesign)?;
        u32::try_from(n)
            .map_err(|_| HardwareError::InvalidDesign(format!("invalid bit offset {n}")))
    };
    Ok(BitRange {
        low: bound(low)?,
        high: bound(high)?,
        dynamic: false,
    })
}

impl Builder<'_, '_> {
    pub(super) fn target(
        &mut self,
        scope: &Scope<'_>,
        expr: &HwExpr,
    ) -> Result<(Endpoint, BTreeSet<Read>)> {
        let mut projection = Projection::default();
        let mut expr = expr;
        let mut address = BTreeSet::new();
        loop {
            self.charge(1)?;
            match expr {
                HwExpr::Ident(name) => {
                    let mut endpoint = self.graph.whole(scope.resolve(name)?);
                    endpoint.bits = projection.apply(endpoint.bits)?;
                    return Ok((endpoint, address));
                }
                HwExpr::Slice { value, high, low } => {
                    projection = projection.through(slice_range(low, high, &scope.params)?)?;
                    expr = value;
                }
                HwExpr::Index { value, index } | HwExpr::IndexedPartSelect { value, index, .. } => {
                    if let Ok(offset) = eval(index, &scope.params) {
                        projection =
                            projection.through(index_range(expr, offset, &scope.params)?)?;
                    } else {
                        address.extend(self.reads(scope, index, Role::Address)?);
                        projection = Projection {
                            part: None,
                            dynamic: true,
                        };
                    }
                    expr = value;
                }
                _ => {
                    return Err(HardwareError::InvalidDesign(format!(
                        "invalid drive target in `{}`",
                        scope.instance
                    )));
                }
            }
        }
    }

    pub(super) fn reads(
        &mut self,
        scope: &Scope<'_>,
        expr: &HwExpr,
        role: Role,
    ) -> Result<BTreeSet<Read>> {
        let all = Projection::default();
        let mut reads = BTreeSet::new();
        let mut pending = vec![(expr, role, all, role == Role::Data)];
        while let Some((expr, role, projection, aligned)) = pending.pop() {
            self.charge(1)?;
            let control = |kind| if role == Role::Data { kind } else { role };
            match expr {
                HwExpr::Ident(name) if scope.params.contains_key(name) => {}
                HwExpr::Ident(name) => {
                    let mut endpoint = self.graph.whole(scope.resolve(name)?);
                    endpoint.bits = projection.apply(endpoint.bits)?;
                    reads.insert(Read {
                        endpoint,
                        role,
                        aligned,
                    });
                }
                HwExpr::Slice { value, high, low } => {
                    let part = projection.through(slice_range(low, high, &scope.params)?)?;
                    pending.push((value, role, part, aligned));
                }
                HwExpr::Index { value, index } | HwExpr::IndexedPartSelect { value, index, .. } => {
                    let memory = matches!(&**value, HwExpr::Ident(name)
                        if scope.names.get(name).is_some_and(|&id|
                            self.graph.nodes[id].signal.kind == SignalKind::Memory));
                    if memory {
                        pending.push((value, role, projection, false));
                        pending.push((index, control(Role::Address), all, false));
                    } else if let Ok(offset) = eval(index, &scope.params) {
                        let part = projection.through(index_range(expr, offset, &scope.params)?)?;
                        pending.push((value, role, part, aligned));
                    } else {
                        let dynamic = Projection {
                            part: None,
                            dynamic: true,
                        };
                        pending.push((value, role, dynamic, false));
                        pending.push((index, control(Role::Address), all, false));
                    }
                }
                HwExpr::Unary {
                    op: HwUnaryOp::Not | HwUnaryOp::BitNot | HwUnaryOp::Signed | HwUnaryOp::Unsigned,
                    expr,
                } => pending.push((expr, role, projection, aligned)),
                HwExpr::Unary { expr, .. } => pending.push((expr, role, all, false)),
                HwExpr::Binary { op, left, right } => {
                    let bitwise = matches!(
                        op,
                        HwBinaryOp::BitAnd | HwBinaryOp::BitOr | HwBinaryOp::BitXor
                    );
                    for value in [left, right] {
                        pending.push((
                            value,
                            role,
                            if bitwise { projection } else { all },
                            aligned && bitwise,
                        ));
                    }
                }
                HwExpr::Mux {
                    cond,
                    then_value,
                    else_value,
                } => {
                    pending.push((cond, control(Role::Condition), all, false));
                    pending.push((then_value, role, projection, aligned));
                    pending.push((else_value, role, projection, aligned));
                }
                HwExpr::Select { arms, default, .. } => {
                    for arm in arms {
                        pending.push((arm.guard(), control(Role::Condition), all, false));
                        pending.push((arm.value(), role, projection, aligned));
                    }
                    pending.push((default, role, projection, aligned));
                }
                HwExpr::Concat(parts) | HwExpr::Call { args: parts, .. } => {
                    for value in parts {
                        pending.push((value, role, all, false));
                    }
                }
                HwExpr::Int(_)
                | HwExpr::Bool(_)
                | HwExpr::HighZ
                | HwExpr::Zero
                | HwExpr::Str(_) => {}
                _ => {
                    return Err(HardwareError::InvalidDesign(format!(
                        "unsupported hardware expression in `{}`",
                        scope.instance
                    )));
                }
            }
        }
        Ok(reads)
    }
}
