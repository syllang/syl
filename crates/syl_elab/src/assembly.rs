//! Deterministic, root-local allocation from typed Syl declarations.
//! Nothing here depends on a backend, processor or arbitration protocol.
use crate::{
    CompileError, TirError,
    program::{ElabCallable, ElabExpr, ElabExprNode, ElabProgram, ElabResolution, ElabStmt},
    tir::TirDesign,
};
use std::collections::{BTreeMap, BTreeSet};
use syl_hir::{DefId, ExprId, LocalId};
use syl_sema::{
    ir::const_mir::assembly::{Limits, StaticError, StaticEval},
    tir::assembly::Endpoint,
};
use syl_span::Span;

/// Read-only explanation of one resulting drive. Names are root-local. The
/// actual lowering uses arena identities which never cross this API boundary.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Binding {
    pub owner: Vec<String>,
    pub key: String,
    pub src: String,
    pub dst: String,
    pub offer: Span,
    pub request: Span,
    pub priority: u32,
    pub capacity: u32,
    /// Why other providers lost, in stable policy and name order.
    pub rejected: Vec<String>,
}

struct Edge {
    owner: DefId,
    source: LocalId,
    target: LocalId,
    source_name: String,
    target_name: String,
    info: Binding,
}

fn error(
    reason: impl Into<String>,
    at: Span,
    related: impl IntoIterator<Item = (Span, String)>,
) -> CompileError {
    CompileError::lowering_with_related(
        TirError::InvalidAssembly {
            reason: reason.into(),
        },
        at,
        related,
    )
}

fn limit(err: StaticError) -> CompileError {
    error(err.to_string(), err.span(), [])
}

/// Validate a dependency DAG without recursion. A dependency names a service,
/// never a source-order position. Kahn's algorithm leaves a witness on failure.
fn dependencies<'a>(
    keys: impl Iterator<Item = &'a str>,
    deps: &[(&'a str, &'a str, Span)],
    root: Span,
) -> Result<(), CompileError> {
    let mut counts: BTreeMap<_, usize> = keys.map(|k| (k, 0)).collect();
    let mut outgoing = BTreeMap::new();
    for &(key, prerequisite, at) in deps {
        for k in [key, prerequisite] {
            if !counts.contains_key(k) {
                return Err(error(
                    format!("unknown dependency {k}"),
                    at,
                    [(root, "assembly scope".into())],
                ));
            }
        }
        *counts.get_mut(key).unwrap() += 1;
        outgoing
            .entry(prerequisite)
            .or_insert_with(Vec::new)
            .push(key);
    }
    let mut ready: Vec<_> = counts
        .iter()
        .filter_map(|(&key, &n)| (n == 0).then_some(key))
        .collect();
    while let Some(key) = ready.pop() {
        for &dst in outgoing.get(key).into_iter().flatten() {
            let n = counts.get_mut(dst).unwrap();
            *n -= 1;
            if *n == 0 {
                ready.push(dst);
            }
        }
    }
    if let Some((&mut_key, _)) = counts.iter().find(|(_, n)| **n > 0) {
        let remaining: BTreeMap<_, _> = deps
            .iter()
            .filter(|(a, b, _)| counts[a] > 0 && counts[b] > 0)
            .map(|&(a, b, at)| (a, (b, at)))
            .collect();
        let mut key = mut_key;
        let mut seen = BTreeSet::new();
        while seen.insert(key) {
            key = remaining[key].0;
        }
        let (next, at) = remaining[key];
        return Err(error(
            format!("dependency cycle involving {key} and {next}"),
            at,
            [(
                remaining[next].1,
                format!("{next} depends on {}", remaining[next].0),
            )],
        ));
    }
    Ok(())
}

fn display(endpoint: &Endpoint<'_>) -> String {
    match endpoint.port {
        Some((unit, port)) => format!("{unit}.{port}"),
        None => endpoint.name.to_owned(),
    }
}

fn allocate<'a>(
    owner: DefId,
    path: &[String],
    rows: &[Endpoint<'a>],
    root: Span,
    result: &mut Vec<Edge>,
) -> Result<(), CompileError> {
    let key = rows[0].key;
    let mut consumers: Vec<_> = rows.iter().filter(|row| row.offer.is_none()).collect();
    consumers.sort_by_key(|row| row.name);
    let Some(first) = consumers.first() else {
        return Ok(());
    };
    let mut offers: Vec<_> = rows
        .iter()
        .filter_map(|row| row.offer.map(|(capacity, rank)| (rank, capacity, row)))
        .collect();
    offers.sort_by_key(|(rank, _, row)| (*rank, row.name));
    let Some(&(fallback_rank, fallback_capacity, fallback)) = offers.first() else {
        return Err(error(
            format!("no provider for {key}"),
            first.at,
            [(root, "assembly scope".into())],
        ));
    };
    // One service has one provider. Filter by capability before comparing
    // policy ranks. A stable display order is never a selection rule.
    let mut eligible = offers
        .iter()
        .copied()
        .filter(|(_, capacity, src)| src.ty == first.ty && (*capacity as usize) >= consumers.len());
    let (rank, capacity, src) =
        eligible
            .next()
            .unwrap_or((fallback_rank, fallback_capacity, fallback));
    if let Some((_, _, other)) = eligible.next().filter(|(r, _, _)| *r == rank) {
        return Err(error(
            format!("ambiguous providers for {key} at priority {rank}"),
            other.at,
            [
                (src.at, "equally ranked provider".into()),
                (first.at, "requested here".into()),
            ],
        ));
    }
    if let Some(extra) = consumers.get(capacity as usize) {
        return Err(error(
            format!(
                "{key} capacity {capacity} exceeded by {} requests",
                consumers.len()
            ),
            extra.at,
            [
                (first.at, "competing request".into()),
                (src.at, "capacity declared here".into()),
            ],
        ));
    }
    // Bound total explanation size as well as the input collection.
    if offers.len().saturating_mul(consumers.len()) > 65_536 {
        return Err(error(
            format!("candidate budget exceeded for {key}"),
            first.at,
            [(src.at, "provider".into())],
        ));
    }
    let rejected: Vec<_> = offers
        .iter()
        .filter(|(_, _, row)| !std::ptr::eq(*row, src))
        .map(|(r, c, row)| {
            let reason = if row.ty != first.ty {
                "type or domain mismatch".to_owned()
            } else if (*c as usize) < consumers.len() {
                format!("capacity {c} below {}", consumers.len())
            } else {
                format!("priority {r} after {rank}")
            };
            format!("{}: {reason}", display(row))
        })
        .collect();
    for dst in consumers {
        if dst.ty != src.ty {
            return Err(error(
                format!(
                    "type or domain mismatch for {key}: expected {}, got {}",
                    dst.ty.label(),
                    src.ty.label()
                ),
                dst.at,
                [
                    (src.at, "selected provider".into()),
                    (src.definition, "source type".into()),
                    (dst.definition, "destination type".into()),
                ],
            ));
        }
        result.push(Edge {
            owner,
            source: src.local,
            target: dst.local,
            source_name: src.name.into(),
            target_name: dst.name.into(),
            info: Binding {
                owner: path.to_vec(),
                key: key.into(),
                src: display(src),
                dst: display(dst),
                offer: src.at,
                request: dst.at,
                priority: rank,
                capacity,
                rejected: rejected.clone(),
            },
        });
    }
    Ok(())
}

fn plan(
    tir: &TirDesign,
    only: Option<&[String]>,
    cancelled: &dyn Fn() -> bool,
) -> Result<Vec<Edge>, CompileError> {
    let mut edges = Vec::new();
    for (&owner, callable) in tir.hir().callables() {
        let Some(cell) = callable.callable_item() else {
            continue;
        };
        let path = tir
            .hir()
            .def(owner)
            .expect("callable definition")
            .canonical_path
            .segments();
        if only.is_some_and(|p| p != path) {
            continue;
        }
        let Some(scope) = tir.assembly(owner, cancelled)? else {
            continue;
        };
        let mut eval = StaticEval::new(tir, Limits::default(), cancelled);
        let records = eval.records(cell.span, scope.endpoints).map_err(limit)?;
        let groups = eval.group_by(&records, |e| e.key).map_err(limit)?;
        let deps = eval.records(cell.span, scope.dependencies).map_err(limit)?;
        dependencies(groups.keys().copied(), deps.rows(), cell.span)?;
        for group in groups.values() {
            allocate(owner, path, group.rows(), cell.span, &mut edges)?;
        }
    }
    edges.sort_by(|a, b| {
        (&a.info.owner, &a.info.key, &a.info.dst).cmp(&(&b.info.owner, &b.info.key, &b.info.dst))
    });
    Ok(edges)
}

/// Re-evaluate the same plan used by both compiler entry points.
pub fn freeze(
    tir: &TirDesign,
    canonical_path: Option<&[String]>,
) -> Result<Vec<Binding>, CompileError> {
    Ok(plan(tir, canonical_path, &|| false)?
        .into_iter()
        .map(|e| e.info)
        .collect())
}

pub(crate) fn install(
    tir: &TirDesign,
    program: &mut ElabProgram,
    only: Option<&[String]>,
    cancelled: &dyn Fn() -> bool,
) -> Result<Vec<Binding>, CompileError> {
    let mut next = tir.hir().exprs().len();
    let mut bindings = Vec::new();
    for Edge {
        owner,
        source,
        target,
        source_name,
        target_name,
        info,
    } in plan(tir, only, cancelled)?
    {
        // Allocate expression identities after all original HIR expressions.
        // Attach the same type/resolution tables as an ordinary identifier.
        let mut ident = |local, name: &str, span| {
            let id = ExprId::new(next);
            next += 1;
            program
                .expr_resolutions_by_id
                .insert((owner, id), ElabResolution::Local(local));
            program
                .expr_types
                .insert((owner, id), program.local_types[&local].clone());
            ElabExpr {
                id,
                node: ElabExprNode::Ident(name.to_owned()),
                span,
            }
        };
        let drive = ElabStmt::Drive {
            target: ident(target, &target_name, info.request),
            value: ident(source, &source_name, info.offer),
            span: info.request,
        };
        let Some(ElabCallable::Cell(cell)) = program.callables.get_mut(&owner) else {
            unreachable!("checked assembly root")
        };
        cell.body.stmts.push(drive);
        bindings.push(info);
    }
    Ok(bindings)
}
