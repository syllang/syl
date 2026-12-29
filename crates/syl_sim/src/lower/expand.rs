//! Iterative depth-first specialization. A suspended block keeps its own
//! lexical scope so child instances and generated siblings retain source order.

use super::{Generate, Lower, Scope};
use crate::{
    constant::{Result, eval, invalid},
    design::{GenerateScope, ParamValue, SimError, TemplateId},
};
use std::{ops::Range, slice};
use syl_hw::{HwItem, ParametricHwItem, ParametricHwModule};

const MAX_INSTANCE_DEPTH: usize = 512;
const MAX_WORK: u64 = 1_000_000;

pub(super) struct Budget {
    remaining: u64,
}

impl Default for Budget {
    fn default() -> Self {
        Self {
            remaining: MAX_WORK,
        }
    }
}

impl Budget {
    fn charge(&mut self, amount: u64) -> Result<()> {
        self.remaining = self.remaining.checked_sub(amount).ok_or_else(|| {
            SimError::Invalid(format!(
                "native specialization exceeds the work budget of {MAX_WORK} units. Reduce generate bounds or instance counts"
            ))
        })?;
        Ok(())
    }

    pub(super) fn instance(
        &mut self,
        depth: usize,
        module: &ParametricHwModule,
        path: &str,
    ) -> Result<()> {
        if depth >= MAX_INSTANCE_DEPTH {
            return invalid(format!(
                "native instance depth exceeds {MAX_INSTANCE_DEPTH} at module {}. Check recursive parameters",
                module.name()
            ));
        }
        self.charge((1 + module.ports().len() + path.len().div_ceil(64)) as u64)
    }

    fn generate(&mut self, scope: &Scope, count: u64) -> Result<()> {
        // Reserve the cost of copying inherited bindings before entering even
        // an empty loop. Nested loops draw from the same budget.
        let cost = 1
            + scope.params.len()
            + scope.signals.len()
            + scope.memories.len()
            + scope.generates.len();
        self.charge(count.saturating_mul(cost as u64))
    }
}

pub(super) struct Block<'a> {
    template: Option<TemplateId>,
    scope: Scope,
    items: slice::Iter<'a, ParametricHwItem>,
    repeat: Option<Repeat<'a>>,
}

struct Repeat<'a> {
    range: Range<u64>,
    label: &'a str,
    index: &'a str,
    items: &'a [ParametricHwItem],
}

impl<'a> Lower<'a> {
    pub(super) fn block(
        &mut self,
        template: Option<TemplateId>,
        items: &'a [ParametricHwItem],
        mut scope: Scope,
    ) -> Result<Block<'a>> {
        self.budget.charge(items.len() as u64)?;
        self.predeclare(items, &mut scope)?;
        Ok(Block {
            template,
            scope,
            items: items.iter(),
            repeat: None,
        })
    }

    pub(super) fn expand(&mut self, root: Block<'a>) -> Result<()> {
        let mut stack = vec![root];
        while let Some(parent) = stack.last_mut() {
            if let Some(child) = self.next_block(parent)? {
                stack.push(child);
            } else {
                if let Some(template) = parent.template {
                    self.active.remove(&template);
                }
                stack.pop();
            }
        }
        Ok(())
    }

    fn next_block(&mut self, parent: &mut Block<'a>) -> Result<Option<Block<'a>>> {
        let scope = &parent.scope;
        loop {
            if let Some(repeat) = &mut parent.repeat {
                if let Some(i) = repeat.range.next() {
                    let mut nested = scope.nested(
                        Generate {
                            label: format!("{}[{i}]", repeat.label),
                            iteration: Some((repeat.index.to_owned(), i)),
                        },
                        || GenerateScope::Iteration {
                            label: repeat.label.to_owned(),
                            variable: repeat.index.to_owned(),
                            index: i,
                        },
                    );
                    nested
                        .params
                        .insert(repeat.index.to_owned(), ParamValue::Nat(i));
                    return self.block(None, repeat.items, nested).map(Some);
                }
                parent.repeat = None;
            }
            match parent.items.next() {
                None => return Ok(None),
                Some(ParametricHwItem::Core {
                    item: HwItem::Instance(inst),
                    origin,
                }) => {
                    return self.child(inst, origin, scope).map(Some);
                }
                Some(ParametricHwItem::Core { item, origin }) => self.core(item, origin, scope)?,
                Some(ParametricHwItem::StaticIf {
                    cond,
                    label,
                    then_items,
                    else_items,
                    ..
                }) => {
                    let then_branch = eval(cond, &scope.params)? != 0;
                    let items = if then_branch { then_items } else { else_items };
                    self.budget.generate(scope, 1)?;
                    let nested = scope.nested(
                        Generate {
                            label: label.clone(),
                            iteration: None,
                        },
                        || GenerateScope::Conditional {
                            label: label.clone(),
                            then_branch,
                        },
                    );
                    return self.block(None, items, nested).map(Some);
                }
                Some(ParametricHwItem::StaticFor {
                    index,
                    start,
                    end,
                    label,
                    items,
                    ..
                }) => {
                    let range = eval(start, &scope.params)?..eval(end, &scope.params)?;
                    self.budget
                        .generate(scope, range.end.saturating_sub(range.start))?;
                    parent.repeat = Some(Repeat {
                        range,
                        label,
                        index,
                        items,
                    });
                }
                _ => return invalid("unrecognized generated item"),
            }
        }
    }
}
