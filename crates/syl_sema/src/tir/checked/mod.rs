//! Opt-in semantic checks for registered hardware. Resolve expressions by HIR
//! identity, so local aliases and imports do not change the checked hardware.

mod fsm;

pub use fsm::{StateMachine, StateTransition};

use super::{BindingRef, TirDesign, TirType, TirTypeTable, TypeId, TypePhaseChecker};
use crate::CompileError;
use std::collections::BTreeMap;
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
}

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
            || !item.attrs.iter().any(|attr| attr.name == "fsm")
        {
            return None;
        }
        let aliases = item
            .body
            .stmts
            .iter()
            .filter_map(|stmt| {
                if let HirStmt::Let {
                    id: Some(id),
                    value: Some(value),
                    ..
                } = stmt
                {
                    Some((*id, value))
                } else {
                    None
                }
            })
            .collect();
        Some(Self {
            context,
            owner,
            item,
            aliases,
        })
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
        self.item.body.stmts.iter().find_map(|stmt| {
            if let HirStmt::Reg {
                id: Some(id),
                name: declared,
                reset,
                span,
                ..
            } = stmt
                && declared == name
            {
                Some(Register {
                    name: declared,
                    id: *id,
                    reset: reset.as_ref(),
                    span: *span,
                })
            } else {
                None
            }
        })
    }

    /// A checked register has a single direct update. Distinguish no update
    /// from multiple drivers and updates under an elaboration guard.
    fn direct_next(&self, name: &str) -> Result<Option<&'a HirBodyExpr>, Span> {
        let mut found = None;
        let mut blocks = vec![(&self.item.body, true)];
        while let Some((body, top)) = blocks.pop() {
            for stmt in &body.stmts {
                match stmt {
                    HirStmt::Reg { name: shadow, .. } if !top && shadow == name => break,
                    HirStmt::Next {
                        name: target,
                        value,
                        span,
                    } if target == name => {
                        if !top || found.replace(value).is_some() {
                            return Err(*span);
                        }
                    }
                    HirStmt::ElabIf {
                        then_block,
                        else_block,
                        ..
                    } => {
                        blocks.push((then_block, false));
                        if let Some(block) = else_block {
                            blocks.push((block, false));
                        }
                    }
                    HirStmt::ElabFor { body, .. } => blocks.push((body, false)),
                    _ => {}
                }
            }
        }
        Ok(found)
    }
}
