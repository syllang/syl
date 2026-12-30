//! Type-checked declarations in an explicit cell scope. The allocator in
//! elaboration only sees resolved local identities and literal policy values.
use super::{BindingRef, TirDesign, TirType};
use crate::{CompileError, TirError};
use std::collections::BTreeMap;
use syl_hir::{DefId, HirBodyExpr, HirExprNode, HirPortDirection, HirStmt, LocalId};
use syl_span::Span;

#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Endpoint<'a> {
    pub key: &'a str,
    pub name: &'a str,
    pub local: LocalId,
    pub ty: &'a TirType,
    pub at: Span,
    pub definition: Span,
    /// None is a request. Offer values are (capacity, priority).
    pub offer: Option<(u32, u32)>,
}

#[derive(Default)]
#[non_exhaustive]
pub struct Scope<'a> {
    pub endpoints: Vec<Endpoint<'a>>,
    pub dependencies: Vec<(&'a str, &'a str, Span)>,
}

fn invalid(at: Span, reason: impl Into<String>) -> CompileError {
    CompileError::lowering_at(
        TirError::InvalidAssembly {
            reason: reason.into(),
        },
        at,
    )
}

fn ident(expr: &HirBodyExpr) -> Result<&str, CompileError> {
    match &expr.node {
        HirExprNode::Ident(name) => Ok(name),
        _ => Err(invalid(expr.span, "expected a local identifier")),
    }
}

fn literal(expr: &HirBodyExpr) -> Result<u32, CompileError> {
    if let HirExprNode::Int(value) = expr.node
        && let Ok(value) = u32::try_from(value)
    {
        return Ok(value);
    }
    Err(invalid(
        expr.span,
        "topology requires a static unsigned 32-bit literal",
    ))
}

impl TirDesign {
    /// No body traversal or endpoint allocation for an ordinary cell.
    pub fn assembly(&self, owner: DefId) -> Result<Option<Scope<'_>>, CompileError> {
        let Some(item) = self
            .hir()
            .callables()
            .get(&owner)
            .and_then(|c| c.callable_item())
        else {
            return Ok(None);
        };
        let mut attrs = item
            .attrs
            .iter()
            .filter(|a| {
                matches!(
                    a.name.as_str(),
                    "assembly" | "offer" | "request" | "depends"
                )
            })
            .peekable();
        let Some(&first) = attrs.peek() else {
            return Ok(None);
        };
        let mut roots = attrs.clone().filter(|a| a.name == "assembly");
        let Some(root) = roots.next() else {
            return Err(invalid(first.span, "declare @assembly on this cell"));
        };
        if !root.args.is_empty() {
            return Err(invalid(root.span, "@assembly takes no arguments"));
        }
        if let Some(other) = roots.next() {
            return Err(CompileError::lowering_with_related(
                TirError::InvalidAssembly {
                    reason: "duplicate @assembly".into(),
                },
                other.span,
                [(root.span, "first root".into())],
            ));
        }
        // Only direct declarations are exported to the assembly scope. In
        // particular, a name from inside a conditional is never an endpoint.
        let mut locals = BTreeMap::new();
        for param in &item.params {
            locals.insert(
                &param.name[..],
                (param.id, Some(param.direction), param.span),
            );
        }
        for stmt in &item.body.stmts {
            if let HirStmt::Signal { name, id, span, .. } = stmt {
                locals.insert(&name[..], (*id, None, *span));
            }
        }
        let mut scope = Scope::default();
        for attr in attrs {
            let args = &attr.args;
            let offer = match (attr.name.as_str(), args.as_slice()) {
                ("assembly", _) => continue,
                ("depends", [key, prerequisite]) => {
                    scope
                        .dependencies
                        .push((ident(key)?, ident(prerequisite)?, attr.span));
                    continue;
                }
                ("offer", [_, _]) => Some((1, 0)),
                ("offer", [_, _, capacity, priority]) => {
                    let n = literal(capacity)?;
                    if n == 0 {
                        return Err(invalid(capacity.span, "zero offer capacity"));
                    }
                    Some((n, literal(priority)?))
                }
                ("request", [_, _]) => None,
                _ => {
                    return Err(invalid(
                        attr.span,
                        format!("invalid @{} arguments", attr.name),
                    ));
                }
            };
            let key = ident(&args[0])?;
            let name = ident(&args[1])?;
            let at = args[1].span;
            let Some(&(Some(local), direction, definition)) = locals.get(name) else {
                return Err(CompileError::lowering_with_related(
                    TirError::InvalidAssembly {
                        reason: format!("unknown endpoint {name} in {}", item.name),
                    },
                    at,
                    [(root.span, "assembly scope".into())],
                ));
            };
            let expected = if offer.is_some() {
                HirPortDirection::In
            } else {
                HirPortDirection::Out
            };
            if direction.is_some_and(|d| d != expected) {
                return Err(CompileError::lowering_with_related(
                    TirError::InvalidAssembly {
                        reason: format!("wrong direction for {name} in @{}", attr.name),
                    },
                    at,
                    [(definition, "port declared here".into())],
                ));
            }
            let ty = self
                .binding_types()
                .get(&BindingRef::Local(local))
                .and_then(|id| self.type_table().get(*id))
                .filter(|t| !matches!(t, TirType::Unknown | TirType::View { .. }))
                .ok_or_else(|| invalid(at, format!("expected a typed whole signal for {name}")))?;
            scope.endpoints.push(Endpoint {
                key,
                name,
                local,
                ty,
                at,
                definition,
                offer,
            });
        }
        Ok(Some(scope))
    }
}
