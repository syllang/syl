//! Finite, per-root static evaluation between type checking and elaboration.
//!
//! The elaborator supplies typed rows and pure operations. No user code runs
//! on the host. User expressions enter through [StaticEval::constant] and
//! execute in const MIR. References borrow signatures from one checked design.

use super::{ConstEvalEnv, ConstMirBuilder, ConstMirProgram, ConstStructValue, ConstValue};
use crate::tir::{Phase, TirDesign};
use std::cell::Cell;
use syl_hir::{DefId, HirBodyExpr};
use syl_span::Span;

mod declaration;
mod records;
pub use declaration::DeclarationRef;
pub use records::Records;

/// Allowances are cumulative across all stages of a single assembly root.
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
pub struct Limits {
    steps: usize,
    records: usize,
    instances: usize,
}

impl Limits {
    pub const fn new(steps: usize, records: usize, instances: usize) -> Self {
        Self {
            steps,
            records,
            instances,
        }
    }
}

impl Default for Limits {
    fn default() -> Self {
        Self::new(1_000_000, 65_536, 4096)
    }
}

#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum StaticError {
    #[error("static assembly cancelled")]
    Cancelled(Span),
    #[error("static assembly exceeded its {0} budget")]
    Exhausted(&'static str, Span),
    #[error("expected a constant record with the same non-generic struct type")]
    InvalidRecord(Span),
    #[error("expected a checked cell or extern cell declaration")]
    InvalidDeclaration(Span),
    #[error("topology requires a checked constant, runtime signals are not allowed")]
    NotConstant(Span),
    #[error("static assembly requires a fully determined value")]
    Unknown(Span),
    #[error("static assembly could not evaluate the expression: {0}")]
    Evaluation(#[source] Box<crate::CompileError>, Span),
}

impl StaticError {
    pub fn span(&self) -> Span {
        match self {
            Self::Cancelled(s)
            | Self::Exhausted(_, s)
            | Self::InvalidRecord(s)
            | Self::InvalidDeclaration(s)
            | Self::NotConstant(s)
            | Self::Unknown(s)
            | Self::Evaluation(_, s) => *s,
        }
    }
}

/// One session per explicit root. Only the elaborator may create instances.
#[non_exhaustive]
pub struct StaticEval<'tir, 'cancel> {
    pub(crate) tir: &'tir TirDesign,
    pub(crate) cancelled: &'cancel dyn Fn() -> bool,
    remaining: Limits,
    program: Option<ConstMirProgram>,
}

impl<'tir, 'cancel> StaticEval<'tir, 'cancel> {
    pub fn new(tir: &'tir TirDesign, limits: Limits, cancelled: &'cancel dyn Fn() -> bool) -> Self {
        Self {
            tir,
            cancelled,
            remaining: limits,
            program: None,
        }
    }

    fn step(&mut self, at: Span) -> Result<(), StaticError> {
        if (self.cancelled)() {
            return Err(StaticError::Cancelled(at));
        }
        Self::charge(&mut self.remaining.steps, "step", at)
    }

    fn charge(remaining: &mut usize, resource: &'static str, at: Span) -> Result<(), StaticError> {
        *remaining = remaining
            .checked_sub(1)
            .ok_or(StaticError::Exhausted(resource, at))?;
        Ok(())
    }

    /// Read a named software record, checking nominal identity even when
    /// two packages declare identical field names and field types. Use the
    /// first row's `kind().def()` as the expected type on subsequent reads.
    pub fn record(
        &mut self,
        value: DefId,
        expected: Option<DefId>,
        at: Span,
    ) -> Result<ConstStructValue, StaticError> {
        self.step(at)?;
        let item = self
            .tir
            .hir()
            .consts()
            .get(&value)
            .ok_or(StaticError::InvalidRecord(at))?;
        let ConstValue::Struct(record) = self.constant(value, &item.value)? else {
            return Err(StaticError::InvalidRecord(at));
        };
        // A DefId identifies a generic declaration, not its specialization.
        // Do not conflate distinct actual arguments under one row kind.
        let kind = record.kind().def();
        if expected.is_some_and(|def| kind != def)
            || !self
                .tir
                .hir()
                .structs()
                .get(&kind)
                .is_some_and(|item| item.generics.is_empty())
        {
            return Err(StaticError::InvalidRecord(at));
        }
        Self::charge(&mut self.remaining.records, "record", at)?;
        Ok(record)
    }

    /// Evaluate a checked expression without any runtime bindings. Unknown
    /// phases are rejected, including untyped attributes and stale HIR ids.
    pub fn constant(
        &mut self,
        owner: DefId,
        expr: &HirBodyExpr,
    ) -> Result<ConstValue, StaticError> {
        let at = expr.span();
        self.step(at)?;
        if self.tir.expr_phases().get(&expr.id()) != Some(&Phase::Const)
            || !self
                .tir
                .hir()
                .expr(expr.id())
                .is_some_and(|e| e.owner == owner && e.span == at)
        {
            return Err(StaticError::NotConstant(at));
        }
        let builder = ConstMirBuilder::new(self.tir);
        let error = |e| StaticError::Evaluation(Box::new(e), at);
        if self.program.is_none() {
            self.program = Some(builder.build().map_err(error)?);
        }
        let program = self.program.as_ref().expect("program just built");
        let mut env = ConstEvalEnv::with_owner(Some(owner));
        // Lowered branch guards may run their own evaluators. Every one of
        // them must debit this same budget, even on speculative failure.
        let remaining = Cell::new(self.remaining.steps);
        let stopped = Cell::new(None);
        let poll = |span| {
            if stopped.get().is_some() {
                return false;
            }
            if (self.cancelled)() {
                stopped.set(Some((span, true)));
            } else if let Some(next) = remaining.get().checked_sub(1) {
                remaining.set(next);
            } else {
                stopped.set(Some((span, false)));
            }
            stopped.get().is_none()
        };
        let evaluator = || program.evaluator().with_step_check(&poll);
        let lowered = super::lower::ExprLowerer::new(&builder, owner)
            .with_step_check(&poll)
            .with_guards(&|guard| evaluator().expr_value(guard, &mut env.clone()).ok())
            .lower_expr(expr);
        let value = evaluator().expr_value(&lowered, &mut env);
        self.remaining.steps = remaining.get();
        match stopped.get() {
            Some((span, true)) => return Err(StaticError::Cancelled(span)),
            Some((span, false)) => return Err(StaticError::Exhausted("step", span)),
            None => {}
        }
        let value = value.map_err(error)?;
        if !concrete(&value) {
            return Err(StaticError::Unknown(at));
        }
        Ok(value)
    }
}

fn concrete(value: &ConstValue) -> bool {
    match value {
        ConstValue::Unknown(_) => false,
        ConstValue::Struct(record) => record.fields().iter().all(|field| concrete(field.value())),
        ConstValue::Bool(_) | ConstValue::Nat(_) | ConstValue::Word(_) => true,
    }
}
