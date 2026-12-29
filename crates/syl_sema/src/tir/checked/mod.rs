//! Opt-in semantic checks for registered hardware. Resolve expressions by HIR
//! identity, so local aliases and imports do not change the checked hardware.

mod fsm;
mod pipeline;

pub use fsm::{StateMachine, StateTransition};
pub use pipeline::{CheckedPipeline, PipelineStage};

use super::{BindingRef, TirDesign, TirType, TirTypeTable, TypeId, TypePhaseChecker};
use crate::CompileError;
use std::collections::{BTreeMap, BTreeSet};
use syl_hir::{
    DefId, HirBodyExpr, HirCallableItem, HirDesign, HirExprNode, HirRegReset, HirResolution,
    HirStmt, LocalId,
};
use syl_span::Span;

#[derive(Clone, Copy)]
struct Context<'a> {
    hir: &'a HirDesign,
    bindings: &'a BTreeMap<BindingRef, TypeId>,
    types: &'a TirTypeTable,
}

struct Cell<'a> {
    context: Context<'a>,
    owner: DefId,
    item: &'a HirCallableItem,
    aliases: BTreeMap<LocalId, &'a HirBodyExpr>,
    registers: BTreeMap<&'a str, Register<'a>>,
    nexts: BTreeMap<&'a str, Driver<'a>>,
    wires: BTreeMap<LocalId, Driver<'a>>,
}

// A checked transfer has one direct driver. Preserve the first ambiguous or
// guarded driver span rather than arbitrarily selecting a branch.
type Driver<'a> = Result<&'a HirBodyExpr, Span>;

#[derive(Clone, Copy)]
struct Register<'a> {
    name: &'a str,
    id: LocalId,
    reset: Option<&'a HirRegReset>,
    span: Span,
}

impl TypePhaseChecker {
    pub(super) fn check_annotations(
        &self,
        owner: DefId,
        item: &HirCallableItem,
        errors: &mut Vec<CompileError>,
    ) {
        let context = Context {
            hir: &self.hir,
            bindings: &self.binding_types,
            types: &self.type_table,
        };
        if let Some(cell) = Cell::new(context, owner, item) {
            errors.extend(cell.machines().filter_map(Result::err));
            errors.extend(cell.pipelines().filter_map(Result::err));
        }
    }
}

impl TirDesign {
    fn context(&self) -> Context<'_> {
        Context {
            hir: self.hir(),
            bindings: self.binding_types(),
            types: self.type_table(),
        }
    }

    fn annotated_cells(&self) -> impl Iterator<Item = Cell<'_>> {
        let context = self.context();
        context
            .hir
            .callables()
            .iter()
            .filter_map(move |(owner, callable)| {
                Cell::new(context, *owner, callable.callable_item()?)
            })
    }
}

impl<'a> Cell<'a> {
    fn new(context: Context<'a>, owner: DefId, item: &'a HirCallableItem) -> Option<Self> {
        // Signature-only dependencies have zero-length synthetic bodies.
        // Their defining modules check the source bodies, including empty {}.
        if item.body.span.start == item.body.span.end
            || !item
                .attrs
                .iter()
                .any(|attr| matches!(attr.name.as_str(), "fsm" | "pipeline"))
        {
            return None;
        }
        let mut cell = Self {
            context,
            owner,
            item,
            aliases: BTreeMap::new(),
            registers: BTreeMap::new(),
            nexts: BTreeMap::new(),
            wires: BTreeMap::new(),
        };
        cell.index_body();
        Some(cell)
    }

    fn index_body(&mut self) {
        let mut blocks = vec![(&self.item.body, true, BTreeSet::new())];
        while let Some((body, top, mut shadowed)) = blocks.pop() {
            for stmt in &body.stmts {
                match stmt {
                    HirStmt::Reg {
                        id: Some(id),
                        name,
                        reset,
                        span,
                        ..
                    } => {
                        if top {
                            self.registers.insert(
                                name,
                                Register {
                                    name,
                                    id: *id,
                                    reset: reset.as_ref(),
                                    span: *span,
                                },
                            );
                        } else {
                            shadowed.insert(name.as_str());
                        }
                    }
                    HirStmt::Let {
                        id: Some(id),
                        value: Some(value),
                        ..
                    } if top => {
                        self.aliases.insert(*id, value);
                    }
                    HirStmt::Signal {
                        id: Some(id),
                        value: Some(value),
                        span,
                        ..
                    } if top => {
                        record_driver(&mut self.wires, *id, value, *span, true);
                    }
                    HirStmt::Drive {
                        target,
                        value,
                        span,
                    } => {
                        if let Some(id) = self.local(target) {
                            record_driver(&mut self.wires, id, value, *span, top);
                        }
                    }
                    HirStmt::Next { name, value, span } if !shadowed.contains(name.as_str()) => {
                        record_driver(&mut self.nexts, name.as_str(), value, *span, top);
                    }
                    HirStmt::ElabIf {
                        then_block,
                        else_block,
                        ..
                    } => {
                        blocks.push((then_block, false, shadowed.clone()));
                        if let Some(block) = else_block {
                            blocks.push((block, false, shadowed.clone()));
                        }
                    }
                    HirStmt::ElabFor { body, .. } => blocks.push((body, false, shadowed.clone())),
                    _ => {}
                }
            }
        }
    }

    fn ty(&self, id: LocalId) -> Option<&'a TirType> {
        let ty = self.context.bindings.get(&BindingRef::Local(id))?;
        self.context.types.get(*ty)
    }

    fn local(&self, expr: &HirBodyExpr) -> Option<LocalId> {
        if !matches!(expr.node, HirExprNode::Ident(_)) {
            return None;
        }
        match self.context.hir.expr_resolutions().get(&expr.id())? {
            HirResolution::Local(id) => Some(*id),
            _ => None,
        }
    }

    fn resolve(&self, mut expr: &'a HirBodyExpr) -> &'a HirBodyExpr {
        // Let initializers refer to earlier bindings. Bound expansion also on
        // partial designs returned to editors during error recovery.
        let mut remaining = self.aliases.len();
        loop {
            if let HirExprNode::Group(inner) = &expr.node {
                expr = inner;
            } else if remaining > 0
                && let Some(value) = self.local(expr).and_then(|id| self.aliases.get(&id))
            {
                remaining -= 1;
                expr = value;
            } else {
                return expr;
            }
        }
    }

    fn register(&self, name: &str) -> Option<Register<'a>> {
        self.registers.get(name).copied()
    }

    fn direct_next(&self, name: &str) -> Result<Option<&'a HirBodyExpr>, Span> {
        self.nexts.get(name).copied().transpose()
    }
}

fn record_driver<'a, K: Ord>(
    drivers: &mut BTreeMap<K, Driver<'a>>,
    key: K,
    value: &'a HirBodyExpr,
    span: Span,
    direct: bool,
) {
    drivers
        .entry(key)
        .and_modify(|existing| {
            if existing.is_ok() {
                *existing = Err(span);
            }
        })
        .or_insert(if direct { Ok(value) } else { Err(span) });
}
