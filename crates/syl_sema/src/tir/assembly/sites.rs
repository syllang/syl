//! Derive the predicate set from the checked calls. A partition's input must
//! have no use outside this recognisable subset. Reject unaccounted uses
//! instead of accepting an incomplete proof.
use super::{
    CompileError, HirBodyExpr, HirExprNode, HirPortDirection, HirResolution, HirStmt, TirDesign,
    ident, invalid,
};
use crate::hir::view::HirDesignViewExt;
use std::collections::BTreeSet;
use syl_hir::{DefId, HirBlock, LocalId};

fn plain(mut expr: &HirBodyExpr) -> &HirBodyExpr {
    while let HirExprNode::Group(inner) = &expr.node {
        expr = inner;
    }
    expr
}

fn unary(expr: &HirBodyExpr) -> Option<(&HirBodyExpr, &HirBodyExpr)> {
    let HirExprNode::Call { callee, args } = &plain(expr).node else {
        return None;
    };
    let [arg] = args.as_slice() else { return None };
    Some((plain(callee), plain(&arg.value)))
}

fn values(block: &HirBlock) -> Vec<&HirBodyExpr> {
    let mut pending = vec![block];
    let mut values = Vec::new();
    while let Some(block) = pending.pop() {
        for stmt in &block.stmts {
            match stmt {
                HirStmt::Signal {
                    value: Some(value), ..
                }
                | HirStmt::Drive { value, .. } => values.push(value),
                HirStmt::ElabIf {
                    then_block,
                    else_block,
                    ..
                } => {
                    pending.push(then_block);
                    pending.extend(else_block.as_ref());
                }
                _ => {}
            }
        }
    }
    values
}

fn reads(tir: &TirDesign, expr: &HirBodyExpr, input: LocalId) -> bool {
    matches!(tir.hir().expr_resolutions().get(&expr.id),Some(HirResolution::Local(id)) if *id==input)
}

pub(super) fn collect<'a>(
    tir: &'a TirDesign,
    owner: DefId,
    source: &HirBodyExpr,
) -> Result<Vec<&'a HirBodyExpr>, CompileError> {
    let name = ident(source)?;
    let cell = tir.hir().callables()[&owner]
        .callable_item()
        .expect("assembly cell");
    if let Some(input) = cell
        .params
        .iter()
        .find(|p| p.name == name && p.direction == HirPortDirection::In)
        .and_then(|p| p.id)
    {
        let mut calls = Vec::new();
        let mut used = BTreeSet::new();
        for (callee, arg) in values(&cell.body).into_iter().filter_map(unary) {
            if reads(tir, arg, input) {
                calls.push(callee);
                used.insert(arg.id);
            }
        }
        for expr in tir.hir().exprs().iter().filter(|expr| expr.owner == owner) {
            if !used.contains(&expr.id)
                && matches!(tir.hir().expr_resolutions().get(&expr.id),Some(HirResolution::Local(id)) if *id==input)
            {
                return Err(invalid(
                    expr.span,
                    format!("partition input {name} must feed a direct predicate drive"),
                ));
            }
        }
        return Ok(calls);
    }
    let Some(map) = tir
        .hir()
        .resolve_def_id(owner, name)
        .and_then(|id| tir.hir().maps().get(&id))
    else {
        return Err(invalid(
            source.span,
            format!("expected a partition input or selector map, got {name}"),
        ));
    };
    let ([param], HirExprNode::Select { arms, .. }) =
        (map.params.as_slice(), &plain(&map.body).node)
    else {
        return Err(invalid(
            map.span,
            "partition selector requires one input and a select expression",
        ));
    };
    let mut calls = Vec::new();
    let mut tags = std::collections::BTreeMap::new();
    for arm in arms {
        let HirExprNode::Int(tag) = plain(&arm.value).node else {
            return Err(invalid(
                arm.value.span,
                "partition selector needs literal tags",
            ));
        };
        if let Some(previous) = tags.insert(tag, arm.value.span) {
            return Err(CompileError::lowering_with_related(
                super::TirError::InvalidAssembly {
                    reason: "duplicate selector tag".into(),
                },
                arm.value.span,
                [(previous, "first selector tag".into())],
            ));
        }
        if matches!(&arm.pattern.node,HirExprNode::Ident(s) if s=="default") {
            continue;
        }
        let Some((callee, arg)) = unary(&arm.pattern) else {
            return Err(invalid(
                arm.pattern.span,
                "selector arm must call a predicate",
            ));
        };
        if !param.id.is_some_and(|id| reads(tir, arg, id)) {
            return Err(invalid(
                arg.span,
                "predicate must use the selector input directly",
            ));
        }
        calls.push(callee);
    }
    Ok(calls)
}
