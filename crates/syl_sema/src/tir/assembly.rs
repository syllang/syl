//! Type-checked declarations in an explicit cell scope. The allocator in
//! elaboration only sees resolved local identities and literal policy values.
use super::{BindingRef, TirDesign, TirType};
use crate::{
    ActualFormalBinder, CompileError, TirError,
    hir::view::HirDesignViewExt,
    ir::const_mir::{
        ConstValue,
        assembly::{Limits, StaticEval},
    },
};
use std::collections::BTreeMap;
use syl_hir::{
    DefId, HirBodyExpr, HirExprNode, HirPortDirection, HirResolution, HirSignatureParam, HirStmt,
    LocalId,
};
use syl_span::Span;

#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Endpoint<'a> {
    pub key: &'a str,
    pub name: &'a str,
    /// For an installed endpoint, the root-local place and its formal.
    pub port: Option<(&'a str, &'a str)>,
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

struct Installation<'a> {
    at: Span,
    declaration: Span,
    ports: BTreeMap<&'a str, (&'a HirSignatureParam, &'a HirBodyExpr)>,
}

fn installations<'a>(
    tir: &'a TirDesign,
    owner: DefId,
    stmts: &'a [HirStmt],
    cancelled: &dyn Fn() -> bool,
) -> Result<BTreeMap<&'a str, Installation<'a>>, CompileError> {
    let mut eval = StaticEval::new(tir, Limits::default(), cancelled);
    let mut units = BTreeMap::new();
    for stmt in stmts {
        let (unit, expr) = match stmt {
            HirStmt::Let {
                name,
                value: Some(expr),
                ..
            } => (Some(name.as_str()), expr),
            HirStmt::Expr(expr) => (None, expr),
            _ => continue,
        };
        let HirExprNode::Place { callee, args, .. } = &expr.node else {
            continue;
        };
        let mut name = callee.as_ref();
        while let HirExprNode::GenericApp { callee, .. } | HirExprNode::Group(callee) = &name.node {
            name = callee;
        }
        let Some(HirResolution::Def(def)) = tir.hir().expr_resolutions().get(&name.id) else {
            return Err(invalid(name.span, "expected resolved cell declaration"));
        };
        let decl = eval
            .declaration(*def, expr.span)
            .map_err(|e| invalid(e.span(), e.to_string()))?;
        if decl.def() == owner {
            return Err(CompileError::lowering_with_related(
                TirError::InvalidAssembly {
                    reason: "recursive placement".into(),
                },
                decl.at(),
                [(decl.definition(), "assembly root".into())],
            ));
        }
        let Some(unit) = unit else { continue };
        let mut binder = ActualFormalBinder::new(decl.params());
        let mut ports = BTreeMap::new();
        for arg in args {
            let formal = binder.resolve(unit, arg.name.as_deref(), arg.value.span)?;
            ports.insert(formal.name.as_str(), (formal, &arg.value));
        }
        let installation = Installation {
            at: decl.at(),
            declaration: decl.definition(),
            ports,
        };
        if let Some(previous) = units.insert(unit, installation) {
            return Err(CompileError::lowering_with_related(
                TirError::InvalidAssembly {
                    reason: format!("duplicate installation {unit}"),
                },
                decl.at(),
                [(previous.at, "first installation".into())],
            ));
        }
    }
    Ok(units)
}

impl TirDesign {
    /// No body traversal or endpoint allocation for an ordinary cell.
    pub fn assembly(
        &self,
        owner: DefId,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Option<Scope<'_>>, CompileError> {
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
        let units = installations(self, owner, &item.body.stmts, cancelled)?;
        let mut policy_eval = StaticEval::new(self, Limits::default(), cancelled);
        let mut policy_kinds = BTreeMap::new();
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
                ("offer", [_, _, policy]) if matches!(policy.node, HirExprNode::Ident(_)) => {
                    let name = ident(policy)?;
                    let Some((def, item)) = self
                        .hir()
                        .resolve_def_id(owner, name)
                        .and_then(|def| self.hir().const_by_def(def).map(|item| (def, item)))
                    else {
                        return Err(invalid(
                            policy.span,
                            format!("{name} must be a static policy constant"),
                        ));
                    };
                    let bad = || {
                        CompileError::lowering_with_related(
                            TirError::InvalidAssembly {
                                reason: "expected a policy record with positive capacity and unsigned rank".into(),
                            },
                            policy.span,
                            [(item.span, "policy defined here".into())],
                        )
                    };
                    let key = ident(&args[0])?;
                    let expected = policy_kinds.get(key).copied();
                    let record = policy_eval
                        .record(def, expected, policy.span)
                        .map_err(|e| {
                            CompileError::lowering_with_related(
                                TirError::InvalidAssembly {
                                    reason: e.to_string(),
                                },
                                e.span(),
                                [(item.span, "policy defined here".into())],
                            )
                        })?;
                    policy_kinds.insert(key, record.kind().def());
                    let field = |name: &str| match record.field_value(name) {
                        Some(ConstValue::Nat(n)) => u32::try_from(*n).ok(),
                        _ => None,
                    };
                    let (Some(capacity), Some(rank)) = (field("capacity"), field("rank")) else {
                        return Err(bad());
                    };
                    if capacity == 0 || record.fields().len() != 2 {
                        return Err(bad());
                    }
                    Some((capacity, rank))
                }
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
            let at = args[1].span;
            // Use the already type-checked actual from this instance. A
            // generic port's type is concrete in the caller's own scope.
            let (name, port, formal_span) =
                if let HirExprNode::Field { base, field } = &args[1].node {
                    let unit = ident(base)?;
                    let Some(inst) = units.get(unit) else {
                        return Err(CompileError::lowering_with_related(
                            TirError::InvalidAssembly {
                                reason: format!("unknown installation {unit}"),
                            },
                            at,
                            [(root.span, "assembly scope".into())],
                        ));
                    };
                    let Some(&(formal, actual)) = inst.ports.get(field.as_str()) else {
                        return Err(CompileError::lowering_with_related(
                            TirError::InvalidAssembly {
                                reason: format!("unknown port {unit}.{field}"),
                            },
                            at,
                            [
                                (inst.at, "installed here".into()),
                                (inst.declaration, "cell declaration".into()),
                            ],
                        ));
                    };
                    let expected = if offer.is_some() {
                        HirPortDirection::Out
                    } else {
                        HirPortDirection::In
                    };
                    if formal.direction != expected {
                        return Err(CompileError::lowering_with_related(
                            TirError::InvalidAssembly {
                                reason: format!("wrong direction for {unit}.{field}"),
                            },
                            at,
                            [
                                (formal.span, "formal port".into()),
                                (actual.span, "actual connection".into()),
                            ],
                        ));
                    }
                    (
                        ident(actual)?,
                        Some((unit, field.as_str())),
                        Some(formal.span),
                    )
                } else {
                    (ident(&args[1])?, None, None)
                };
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
            if direction.is_some_and(|d| d != expected || port.is_some()) {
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
                port,
                local,
                ty,
                at,
                definition: formal_span.unwrap_or(definition),
                offer,
            });
        }
        Ok(Some(scope))
    }
}
