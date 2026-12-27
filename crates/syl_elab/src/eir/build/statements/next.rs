use std::collections::{BTreeMap, BTreeSet};

use crate::{
    CompileError, DriverError, EirError,
    eir::{EirExpr, EirItem, EirPlace, EirSignalActivity},
    program::{ElabBlock, ElabStmt},
};
use syl_span::Span;

use super::{EirBuilder, Env, RegEmit};

#[derive(Default)]
pub(super) struct Branch {
    pub(super) items: Vec<EirItem>,
    pub(super) updates: Updates,
}

pub(super) struct Update {
    pub(super) value: EirExpr,
    pub(super) reads: Vec<EirExpr>,
    pub(super) span: Span,
}

// Resolve the target at the statement. A later declaration with the same
// Syl spelling can shadow it without changing the earlier assignment.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Target {
    name: String,
    physical: String,
}

/// Evaluate each update in its lexical environment, then attach it to the
/// clocked item in its declaring block. Only updates of enclosing registers
/// escape a conditional branch.
#[derive(Default)]
pub(super) struct Updates(BTreeMap<Target, Update>);

impl Updates {
    pub(super) fn record(
        &mut self,
        name: &str,
        env: &Env,
        update: Update,
    ) -> Result<(), CompileError> {
        let Some(EirExpr::Ident(physical)) = env.var(name).map(|var| &var.code) else {
            return Err(CompileError::lowering_at(
                DriverError::NextTargetIsNotReg {
                    name: name.to_owned(),
                },
                update.span,
            ));
        };
        self.insert(
            Target {
                name: name.to_owned(),
                physical: physical.clone(),
            },
            update,
        )
    }

    fn insert(&mut self, target: Target, update: Update) -> Result<(), CompileError> {
        let span = update.span;
        match self.0.entry(target) {
            std::collections::btree_map::Entry::Vacant(entry) => {
                entry.insert(update);
                Ok(())
            }
            std::collections::btree_map::Entry::Occupied(entry) => Err(CompileError::lowering_at(
                DriverError::DuplicateNextDriver {
                    name: entry.key().name.clone(),
                },
                span,
            )),
        }
    }

    pub(super) fn merge_if(
        &mut self,
        cond: &EirExpr,
        span: Span,
        (mut yes, mut no): (Self, Self),
    ) -> Result<(), CompileError> {
        let names: BTreeSet<_> = yes.0.keys().chain(no.0.keys()).cloned().collect();
        for target in names {
            let hold = || Update {
                value: EirExpr::ident(&target.physical),
                reads: Vec::new(),
                span,
            };
            let mut lhs = yes.0.remove(&target).unwrap_or_else(hold);
            let rhs = no.0.remove(&target).unwrap_or_else(hold);
            if lhs.reads != rhs.reads {
                lhs.reads.extend(rhs.reads);
            }
            self.insert(
                target,
                Update {
                    value: if lhs.value == rhs.value {
                        lhs.value
                    } else {
                        EirExpr::mux(cond.clone(), lhs.value, rhs.value)
                    },
                    reads: lhs.reads,
                    span,
                },
            )?;
        }
        Ok(())
    }

    pub(super) fn bind(
        mut self,
        body: &ElabBlock,
        env: &Env,
        items: &mut [EirItem],
        outer: &mut Self,
    ) -> Result<(), CompileError> {
        if self.0.is_empty() {
            return Ok(());
        }
        let locals: BTreeMap<_, _> = body
            .stmts
            .iter()
            .filter_map(|stmt| {
                if let ElabStmt::Reg { name, .. } = stmt {
                    let physical = env.local_name(name);
                    Some((
                        physical.clone(),
                        Target {
                            name: name.clone(),
                            physical,
                        },
                    ))
                } else {
                    None
                }
            })
            .collect();
        for item in items {
            if let EirItem::ClockedStorage {
                target: EirPlace::Ident(physical),
                next,
                reads,
                origin,
                ..
            } = item
                && let Some(target) = locals.get(physical)
                && let Some(update) = self.0.remove(target)
            {
                *next = update.value;
                reads.extend(update.reads);
                *origin = env.origin(update.span);
            }
        }
        for (target, update) in self.0 {
            outer.insert(target, update)?;
        }
        Ok(())
    }

    pub(super) fn ensure_bound(self) -> Result<(), CompileError> {
        // An update cannot escape a loop into a single clocked driver.
        if let Some((_, update)) = self.0.first_key_value() {
            return Err(CompileError::lowering_at(
                EirError::InvalidElaborationExpression,
                update.span,
            ));
        }
        Ok(())
    }
}

impl<'a, C> EirBuilder<'a, C>
where
    C: crate::const_eval::ConstValueElaborator + ?Sized,
{
    /// Keep references to branch-local hardware inside their generate block.
    /// A single, register-width net crosses each boundary. In a branch with no
    /// update the net is unused and the parent mux selects the old value.
    pub(super) fn export_nexts(
        &self,
        mut branches: [&mut Branch; 2],
        env: &Env,
        span: Span,
    ) -> Result<Vec<EirItem>, CompileError> {
        if branches.iter().all(|b| b.items.is_empty()) {
            return Ok(Vec::new());
        }
        let names: BTreeSet<_> = branches
            .iter()
            .flat_map(|b| b.updates.0.keys().cloned())
            .collect();
        let mut declarations = Vec::new();
        for target in names {
            let name = &target.name;
            let reg = env.var(name).ok_or_else(|| {
                CompileError::lowering_at(
                    DriverError::NextTargetIsNotReg { name: name.clone() },
                    span,
                )
            })?;
            let wire = env.wire_label(&env.local_name(&format!("syl_next_{name}")), span);
            declarations.push(EirItem::Signal {
                name: wire.clone(),
                domain: self.port_domain(&reg.ty),
                width: self.width_bound(env.owner, &reg.ty),
                activity: EirSignalActivity::Required,
                origin: env.origin(span),
            });
            for branch in &mut branches {
                let rhs = if let Some(update) = branch.updates.0.get_mut(&target) {
                    std::mem::replace(
                        update,
                        Update {
                            value: EirExpr::ident(&wire),
                            reads: vec![EirExpr::ident(&wire)],
                            span: update.span,
                        },
                    )
                } else {
                    Update {
                        value: EirExpr::Zero,
                        reads: Vec::new(),
                        span,
                    }
                };
                branch.items.push(EirItem::Drive {
                    lhs: EirPlace::Ident(wire.clone()),
                    rhs: rhs.value,
                    reads: rhs.reads,
                    origin: env.origin(rhs.span),
                });
            }
        }
        Ok(declarations)
    }

    pub(super) fn emit_reg(
        &self,
        request: RegEmit<'_>,
        env: &mut Env,
    ) -> Result<Vec<EirItem>, CompileError> {
        let ty = request.ty.ok_or_else(|| {
            CompileError::lowering_at(EirError::RegisterRequiresType, request.span)
        })?;
        let ty = self.subst_type_vars(&ty, &env.type_replacements);
        let physical_name = env.local_name(request.name);
        let width = self.width_bound(env.owner, &ty);
        let mut reads = Vec::new();
        let (clock, reset) =
            self.register_clock_reset(request.reset, request.span, env, &mut reads)?;
        env.insert(request.name, EirExpr::ident(&physical_name), ty);
        Ok(vec![
            EirItem::Storage {
                width,
                name: physical_name.clone(),
                origin: env.origin(request.span).with_field(request.name),
            },
            EirItem::ClockedStorage {
                clock,
                target: EirPlace::Ident(physical_name.clone()),
                reset: reset.map(Box::new),
                next: EirExpr::ident(&physical_name),
                reads,
                origin: env.origin(request.span),
            },
        ])
    }
}
