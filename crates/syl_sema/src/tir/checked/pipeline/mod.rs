//! Check lockstep register paths. A stage advances on an unstalled edge.
//! Flush clears all valid bits even when stalled. A word in an invalid slot
//! carries no data guarantee. Elastic paths have different timing and cannot
//! be described by this annotation.

mod transfer;

use super::{Cell, Register, TirDesign, TirType};
use crate::{CompileError, TirError};
use std::collections::BTreeSet;
use syl_hir::{DefId, HirAttribute, HirBodyExpr, HirExprNode, HirPortDirection, LocalId};
use syl_span::Span;

/// A checked path from two inputs to two outputs with a fixed number of
/// advancing edges. All IDs belong to the current typed design.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct CheckedPipeline {
    /// Cell containing the checked paths.
    pub owner: DefId,
    /// Input payload port.
    pub payload_in: LocalId,
    /// Input validity port.
    pub valid_in: LocalId,
    /// Output payload port.
    pub payload_out: LocalId,
    /// Output validity port.
    pub valid_out: LocalId,
    /// Clock shared by all stages.
    pub clock: LocalId,
    /// Reset shared by all stages. Reset invalidates every slot.
    pub reset: LocalId,
    /// Optional active-high input that freezes every stage.
    pub stall: Option<LocalId>,
    /// Optional active-high input that clears validity before considering stall.
    pub flush: Option<LocalId>,
    /// Register pairs ordered from input to output.
    pub stages: Vec<PipelineStage>,
}

/// Registers carrying one payload and its validity over the same edge.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct PipelineStage {
    /// Register for the payload.
    pub payload: LocalId,
    /// Register for the validity bit.
    pub valid: LocalId,
}

impl CheckedPipeline {
    /// Number of advancing edges from input sampling to updated output.
    pub fn latency(&self) -> usize {
        self.stages.len()
    }
}

impl TirDesign {
    /// Returns checked lockstep pipelines, in declaration order within a cell.
    /// Only explicitly annotated paths are considered.
    pub fn pipelines(&self) -> Result<Vec<CheckedPipeline>, CompileError> {
        let mut result = Vec::new();
        for cell in self.annotated_cells() {
            for pipeline in cell.pipelines() {
                result.push(pipeline?);
            }
        }
        Ok(result)
    }
}

#[derive(Clone, Copy)]
struct Controls {
    stall: LocalId,
    flush: LocalId,
}

#[derive(Clone, Copy)]
struct Lane {
    input: LocalId,
    output: LocalId,
    validity: bool,
}

fn invalid(reason: impl Into<String>, span: Span) -> CompileError {
    CompileError::lowering_at(
        TirError::InvalidPipeline {
            reason: reason.into(),
        },
        span,
    )
}

fn flow(reason: impl Into<String>, span: Span) -> CompileError {
    CompileError::lowering_at(
        TirError::PipelineFlowMismatch {
            reason: reason.into(),
        },
        span,
    )
}

fn unsupported(reason: impl Into<String>, span: Span) -> CompileError {
    CompileError::lowering_at(
        TirError::PipelineUnsupported {
            reason: reason.into(),
        },
        span,
    )
}

impl<'a> Cell<'a> {
    pub(super) fn pipelines(&self) -> impl Iterator<Item = Result<CheckedPipeline, CompileError>> {
        let mut payloads = BTreeSet::new();
        self.item
            .attrs
            .iter()
            .filter(|attr| attr.name == "pipeline")
            .map(move |attr| {
                let pipeline = self.pipeline(attr)?;
                if !payloads.insert(pipeline.payload_out) {
                    return Err(invalid(
                        "duplicate pipeline for this payload output",
                        attr.span,
                    ));
                }
                Ok(pipeline)
            })
    }

    fn pipeline(&self, attr: &HirAttribute) -> Result<CheckedPipeline, CompileError> {
        use HirPortDirection::{In, Out};
        let args = &attr.args;
        if !matches!(args.len(), 5 | 7) {
            return Err(invalid(
                "expected payload_in, valid_in, payload_out, valid_out, latency and optionally stall, flush",
                attr.span,
            ));
        }
        let payload = Lane {
            input: self.port(&args[0], In, false)?,
            output: self.port(&args[2], Out, false)?,
            validity: false,
        };
        let validity = Lane {
            input: self.port(&args[1], In, true)?,
            output: self.port(&args[3], Out, true)?,
            validity: true,
        };
        let latency = &args[4];
        let HirExprNode::Int(n) = latency.node else {
            return Err(invalid(
                "latency must be a positive integer literal",
                latency.span(),
            ));
        };
        let expected = usize::try_from(n)
            .ok()
            .filter(|n| *n > 0)
            .ok_or_else(|| invalid("latency must be a positive stage count", latency.span()))?;
        let controls = if args.len() == 7 {
            Some(Controls {
                stall: self.port(&args[5], In, true)?,
                flush: self.port(&args[6], In, true)?,
            })
        } else {
            None
        };
        let mut roles = BTreeSet::from([
            payload.input,
            payload.output,
            validity.input,
            validity.output,
        ]);
        if let Some(control) = controls {
            roles.extend([control.stall, control.flush]);
        }
        if roles.len() != args.len() - 1 {
            return Err(invalid(
                "each pipeline role needs a distinct port",
                attr.span,
            ));
        }
        if self.ty(payload.input) != self.ty(payload.output) {
            return Err(invalid(
                "payload input and output must have the same type",
                args[2].span(),
            ));
        }

        let data = self.trace(payload, controls, args[2].span())?;
        let valid = self.trace(validity, controls, args[3].span())?;
        if data.len() != expected || valid.len() != expected {
            return Err(CompileError::lowering_with_related(
                TirError::PipelineLatencyMismatch {
                    expected,
                    payload: data.len(),
                    valid: valid.len(),
                },
                latency.span(),
                [
                    (
                        args[2].span(),
                        format!("payload path crosses {} registers", data.len()),
                    ),
                    (
                        args[3].span(),
                        format!("valid path crosses {} registers", valid.len()),
                    ),
                ],
            ));
        }
        let (clock, reset) = self.check_controls(&data, &valid)?;
        let stages = data
            .iter()
            .zip(valid)
            .map(|(d, v)| PipelineStage {
                payload: d.id,
                valid: v.id,
            })
            .collect();
        Ok(CheckedPipeline {
            owner: self.owner,
            payload_in: payload.input,
            valid_in: validity.input,
            payload_out: payload.output,
            valid_out: validity.output,
            clock,
            reset,
            stall: controls.map(|c| c.stall),
            flush: controls.map(|c| c.flush),
            stages,
        })
    }

    fn port(
        &self,
        arg: &HirBodyExpr,
        direction: HirPortDirection,
        bit: bool,
    ) -> Result<LocalId, CompileError> {
        let HirExprNode::Ident(name) = &arg.node else {
            return Err(invalid("expected a port name", arg.span()));
        };
        let label: &'static str = direction.into();
        let id = self
            .item
            .params
            .iter()
            .find(|p| p.name == *name && p.direction == direction)
            .and_then(|p| p.id)
            .or_else(|| {
                self.item
                    .result
                    .as_ref()
                    .filter(|r| direction == HirPortDirection::Out && r.name == *name)
                    .and_then(|r| r.id)
            })
            .ok_or_else(|| {
                invalid(
                    format!("{name} must be declared as an {label} port"),
                    arg.span(),
                )
            })?;
        let ty = self.ty(id);
        if bit && !matches!(ty, Some(TirType::Bit)) {
            return Err(invalid(format!("{name} must be a Bit port"), arg.span()));
        }
        if matches!(
            ty,
            None | Some(TirType::Unknown | TirType::Clock { .. } | TirType::Reset { .. })
        ) {
            return Err(invalid(
                format!("{name} must carry hardware data"),
                arg.span(),
            ));
        }
        Ok(id)
    }

    fn trace(
        &self,
        lane: Lane,
        controls: Option<Controls>,
        mut span: Span,
    ) -> Result<Vec<Register<'a>>, CompileError> {
        let mut visited = BTreeSet::new();
        let mut path = Vec::new();
        let mut cursor = lane.output;
        while cursor != lane.input {
            if !visited.insert(cursor) {
                return Err(flow("path feeds back before reaching its input", span));
            }
            let local = self
                .context
                .hir
                .local(cursor)
                .ok_or_else(|| unsupported("unresolved path binding", span))?;
            let driver = if let Some(reg) = self.register(&local.name).filter(|r| r.id == cursor) {
                path.push(reg);
                self.transfer(reg, lane.validity, controls)?
            } else if let Some(wire) = self.wires.get(&cursor) {
                wire.map_err(|s| unsupported("wire needs one unconditional driver", s))?
            } else if self
                .item
                .params
                .iter()
                .any(|p| p.id == Some(cursor) && p.direction == HirPortDirection::In)
            {
                return Err(flow(
                    format!("path starts at unexpected input {}", local.name),
                    span,
                ));
            } else {
                return Err(unsupported(
                    format!("cannot trace {} through a direct driver", local.name),
                    span,
                ));
            };
            let source = self.resolve(driver);
            span = source.span();
            cursor = self
                .local(source)
                .ok_or_else(|| unsupported("expected a direct register or input transfer", span))?;
        }
        path.reverse();
        Ok(path)
    }
}
