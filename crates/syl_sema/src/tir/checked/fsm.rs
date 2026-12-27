//! Structural state-machine analysis for cells annotated with `@fsm(register)`.

use super::{Cell, Register, TirDesign, TirType};
use crate::tir::{BuiltinIntrinsic, BuiltinResolver};
use crate::{CompileError, TirError};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use syl_hir::{
    DefId, HirAttribute, HirBodyExpr, HirEnumItem, HirExprNode, HirMatchArm, LocalId, MirPattern,
};
use syl_span::Span;

/// A checked enum register and its structural transition graph.
///
/// The graph includes every possible branch without proving that a runtime
/// guard can fire. Absence of a path rules a state out. Presence of a path
/// alone cannot establish that an input trace reaches that state.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct StateMachine {
    /// Cell containing the register.
    pub owner: DefId,
    /// Resolved register, suitable for lookup in the same HIR snapshot.
    pub register: LocalId,
    /// Enum defining the legal states and their encodings.
    pub enumeration: DefId,
    /// Variant selected on reset.
    pub reset: String,
    /// Explicit wildcard target for encodings outside the legal states.
    pub recovery: Option<String>,
    /// Unique edges, including holds, in source order.
    pub transitions: Vec<StateTransition>,
}

/// One structural edge in a checked state machine.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct StateTransition {
    /// Variant matched by the current-state arm.
    pub from: String,
    /// Assigned variant, equal to `from` for a hold.
    pub to: String,
    /// First expression contributing this edge.
    pub span: Span,
}

impl TirDesign {
    /// Extracts explicitly checked machines from resolved cell bodies.
    /// Partial designs can return a diagnostic if an annotation is incomplete.
    pub fn state_machines(&self) -> Result<Vec<StateMachine>, CompileError> {
        let mut result = Vec::new();
        for cell in self.annotated_cells() {
            for machine in cell.machines() {
                result.push(machine?);
            }
        }
        Ok(result)
    }
}

fn invalid(reason: impl Into<String>, span: Span) -> CompileError {
    CompileError::lowering_at(
        TirError::InvalidFsm {
            reason: reason.into(),
        },
        span,
    )
}

impl<'a> Cell<'a> {
    pub(super) fn machines(&self) -> impl Iterator<Item = Result<StateMachine, CompileError>> {
        let mut seen = BTreeSet::new();
        self.item
            .attrs
            .iter()
            .filter(|attr| attr.name == "fsm")
            .map(move |attr| {
                let analyzer = self.analyzer(attr)?;
                if !seen.insert(analyzer.reg.id) {
                    return Err(invalid(
                        format!("duplicate @fsm for {}", analyzer.reg.name),
                        attr.span,
                    ));
                }
                analyzer.check()
            })
    }

    fn analyzer(&self, attr: &HirAttribute) -> Result<Analyzer<'a, '_>, CompileError> {
        let [arg] = attr.args.as_slice() else {
            return Err(invalid("expected @fsm(register)", attr.span));
        };
        let HirExprNode::Ident(name) = &arg.node else {
            return Err(invalid("expected a register name", arg.span()));
        };
        let reg = self
            .register(name)
            .ok_or_else(|| invalid(format!("{name} must name a top-level register"), arg.span()))?;
        let wrong_type = || invalid(format!("{name} must have an enum type"), reg.span);
        let Some(TirType::Named { def: Some(id), .. }) = self.ty(reg.id) else {
            return Err(wrong_type());
        };
        let enumeration = self.context.hir.enums().get(id).ok_or_else(wrong_type)?;
        Ok(Analyzer {
            cell: self,
            reg,
            enum_id: *id,
            enumeration,
        })
    }
}

struct Analyzer<'a, 'cell> {
    cell: &'cell Cell<'a>,
    reg: Register<'a>,
    enum_id: DefId,
    enumeration: &'a HirEnumItem,
}

impl<'a> Analyzer<'a, '_> {
    fn check(&self) -> Result<StateMachine, CompileError> {
        let reset = self.reg.reset.ok_or_else(|| {
            invalid(
                format!("{} needs an enum reset state", self.reg.name),
                self.reg.span,
            )
        })?;
        let initial = self.named(&reset.value, "reset")?;
        let value = self
            .cell
            .direct_next(self.reg.name)
            .map_err(|span| self.unsupported("use one unconditional next statement", span))?
            .ok_or_else(|| invalid(format!("missing next for {}", self.reg.name), self.reg.span))?;
        let update = self.cell.resolve(value);
        let HirExprNode::Match { expr, arms } = &update.node else {
            return Err(self.unsupported("next must match the current state", update.span()));
        };
        if self.cell.local(self.cell.resolve(expr)) != Some(self.reg.id) {
            return Err(self.unsupported("match the annotated register itself", expr.span()));
        }
        let mut machine = StateMachine {
            owner: self.cell.owner,
            register: self.reg.id,
            enumeration: self.enum_id,
            reset: initial.to_owned(),
            recovery: None,
            transitions: Vec::new(),
        };
        let mut sources = BTreeMap::new();
        let mut coverage_span = expr.span();
        for arm in arms {
            match &arm.pattern {
                MirPattern::Wildcard(span) => {
                    coverage_span = *span;
                    machine.recovery =
                        Some(self.named(&arm.value, "wildcard recovery")?.to_owned());
                }
                MirPattern::Path(path, span) if !path.is_empty() => {
                    let state = &path[path.len() - 1];
                    if sources.insert(state.as_str(), *span).is_some() {
                        return Err(invalid(format!("duplicate transition for .{state}"), *span));
                    }
                    self.collect_edges(state, arm, &mut machine.transitions)?;
                }
                _ => return Err(self.unsupported("use named enum patterns", arm.value.span())),
            }
        }
        for state in &self.enumeration.variants {
            if !sources.contains_key(state.name.as_str()) {
                return Err(CompileError::lowering_with_related(
                    TirError::FsmMissingTransition {
                        register: self.reg.name.into(),
                        state: state.name.clone(),
                    },
                    coverage_span,
                    [(state.span, "state declared here".into())],
                ));
            }
        }
        // No graph conclusions until every target is known and every source
        // is explicit. A recovery arm is never an edge from a legal state.
        let reached = machine.reachable();
        for state in &self.enumeration.variants {
            if !reached.contains(state.name.as_str()) {
                return Err(CompileError::lowering_with_related(
                    TirError::FsmUnreachableState {
                        register: self.reg.name.into(),
                        state: state.name.clone(),
                        reset: initial.into(),
                    },
                    sources[state.name.as_str()],
                    [(reset.value.span(), "reset state selected here".into())],
                ));
            }
        }
        Ok(machine)
    }

    fn collect_edges(
        &self,
        source: &str,
        arm: &'a HirMatchArm,
        edges: &mut Vec<StateTransition>,
    ) -> Result<(), CompileError> {
        let mut visited = BTreeSet::new();
        let mut targets = BTreeSet::new();
        let mut pending = vec![&arm.value];
        while let Some(value) = pending.pop() {
            let expr = self.cell.resolve(value);
            if !visited.insert(expr.id()) {
                continue;
            }
            let target = match &expr.node {
                HirExprNode::Select { arms, .. } => {
                    for (index, arm) in arms.iter().enumerate().rev() {
                        let default =
                            matches!(&arm.pattern.node, HirExprNode::Ident(n) if n == "default");
                        if default != (index + 1 == arms.len()) {
                            return Err(self.unsupported(
                                "select needs one final default",
                                arm.pattern.span(),
                            ));
                        }
                        pending.push(&arm.value);
                    }
                    continue;
                }
                HirExprNode::Match { arms, .. } => {
                    pending.extend(arms.iter().rev().map(|a| &a.value));
                    continue;
                }
                _ if self.cell.local(expr) == Some(self.reg.id) => source,
                HirExprNode::Call { callee, .. }
                    if matches!(
                        BuiltinResolver::new(self.cell.context.hir, Some(self.cell.owner))
                            .resolve_call_callee(callee),
                        Some(BuiltinIntrinsic::Zero | BuiltinIntrinsic::HighZ)
                    ) =>
                {
                    self.named(expr, "a transition")?
                }
                _ if self.cell.context.hir.enum_variant_expr(expr).is_some()
                    || matches!(expr.node, HirExprNode::Int(_) | HirExprNode::Bool(_)) =>
                {
                    self.named(expr, "a transition")?
                }
                _ => {
                    return Err(self.unsupported(
                        "target must be a variant, a hold, a select or a match",
                        expr.span(),
                    ));
                }
            };
            if targets.insert(target) {
                edges.push(StateTransition {
                    from: source.into(),
                    to: target.into(),
                    span: expr.span(),
                });
            }
        }
        Ok(())
    }

    fn named(&self, expr: &'a HirBodyExpr, role: &str) -> Result<&'a str, CompileError> {
        let expr = self.cell.resolve(expr);
        if let Some((id, name)) = self.cell.context.hir.enum_variant_expr(expr)
            && id == self.enum_id
        {
            Ok(name)
        } else {
            Err(CompileError::lowering_at(
                TirError::FsmIllegalState {
                    register: self.reg.name.into(),
                    enumeration: self.enumeration.name.clone(),
                    role: role.into(),
                },
                expr.span(),
            ))
        }
    }

    fn unsupported(&self, reason: &str, span: Span) -> CompileError {
        CompileError::lowering_with_related(
            TirError::FsmUnsupportedTransition {
                register: self.reg.name.into(),
                reason: reason.into(),
            },
            span,
            [(self.reg.span, "checked register declared here".into())],
        )
    }
}

impl StateMachine {
    fn reachable(&self) -> BTreeSet<&str> {
        let mut graph = BTreeMap::<&str, Vec<&str>>::new();
        for edge in &self.transitions {
            graph.entry(&edge.from).or_default().push(&edge.to);
        }
        let mut seen = BTreeSet::from([self.reset.as_str()]);
        let mut queue = VecDeque::from([self.reset.as_str()]);
        while let Some(state) = queue.pop_front() {
            if let Some(targets) = graph.get(state) {
                for &target in targets {
                    if seen.insert(target) {
                        queue.push_back(target);
                    }
                }
            }
        }
        seen
    }
}
