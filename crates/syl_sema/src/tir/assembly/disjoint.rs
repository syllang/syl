//! Check a finite partition of masked word predicates. Read the same map
//! bodies as Map IR. No shadow table of masks, values or domain names.
use super::{
    BindingRef, CompileError, HirBodyExpr, HirExprNode, Span, TirDesign, TirError, TirType, ident,
    invalid, literal,
};
use crate::hir::view::HirDesignViewExt;
use crate::tir::TirConstTerm;
use std::collections::BTreeMap;
use syl_hir::{DefId, HirAttribute};
use syl_syntax::BinaryOp;

fn ungroup(mut expr: &HirBodyExpr) -> &HirBodyExpr {
    while let HirExprNode::Group(inner) = &expr.node {
        expr = inner;
    }
    expr
}

fn binary(expr: &HirBodyExpr, operation: BinaryOp) -> Option<(&HirBodyExpr, &HirBodyExpr)> {
    if let HirExprNode::Binary { op, left, right } = &ungroup(expr).node
        && *op == operation
    {
        Some((ungroup(left), ungroup(right)))
    } else {
        None
    }
}

struct Pattern<'a> {
    name: &'a str,
    def: DefId,
    width: u64,
    mask: u128,
    value: u128,
    definition: Span,
    declaration: Span,
}

fn resolve<'a>(
    tir: &TirDesign,
    owner: DefId,
    expr: &'a HirBodyExpr,
) -> Result<Vec<Pattern<'a>>, CompileError> {
    let name = ident(expr)?;
    let target = match tir.hir().expr_resolutions().get(&expr.id) {
        Some(syl_hir::HirResolution::Def(id)) => Some(*id),
        Some(_) => None,
        None => tir.hir().resolve_def_id(owner, name),
    };
    let Some(map) = target.and_then(|id| tir.hir().maps().get(&id)) else {
        return Err(invalid(
            expr.span,
            format!("expected a predicate map, got {name}"),
        ));
    };
    let bad = || {
        CompileError::lowering_with_related(
            TirError::InvalidAssembly {
                reason: format!(
                    "{name} must be a masked predicate (input and mask) eq value on a fixed unsigned word"
                ),
            },
            expr.span,
            [(map.span, "predicate defined here".into())],
        )
    };
    let [param] = map.params.as_slice() else {
        return Err(bad());
    };
    let Some(TirType::UInt {
        width: TirConstTerm::NatLiteral(width),
    }) = param
        .id
        .and_then(|id| tir.binding_types().get(&BindingRef::Local(id)))
        .and_then(|id| tir.type_table().get(*id))
    else {
        return Err(bad());
    };
    if !map.generics.is_empty() || !(1..=128).contains(width) {
        return Err(bad());
    }
    let mut alternatives = vec![&map.body];
    let mut out = Vec::new();
    while let Some(part) = alternatives.pop() {
        if let Some((left, right)) = binary(part, BinaryOp::OrWord) {
            alternatives.push(right);
            alternatives.push(left);
            continue;
        }
        let (masked, value) = binary(part, BinaryOp::EqWord).ok_or_else(bad)?;
        let (input, mask) = binary(masked, BinaryOp::AndWord).ok_or_else(bad)?;
        let (HirExprNode::Ident(input), HirExprNode::Int(mask), HirExprNode::Int(value)) =
            (&input.node, &mask.node, &value.node)
        else {
            return Err(bad());
        };
        if input != &param.name || value & !mask != 0 || (*width < 128 && (*mask >> width) != 0) {
            return Err(bad());
        }
        out.push(Pattern {
            name,
            def: target.expect("resolved predicate"),
            width: *width,
            mask: *mask,
            value: *value,
            definition: part.span,
            declaration: expr.span,
        });
    }
    Ok(out)
}

#[derive(Default)]
struct Group<'a> {
    domain: Option<DefId>,
    predicates: usize,
    expected: Option<(u32, Span)>,
    patterns: Vec<Pattern<'a>>,
}

pub(super) fn check(
    tir: &TirDesign,
    owner: DefId,
    attrs: &[HirAttribute],
    cancelled: &dyn Fn() -> bool,
) -> Result<(), CompileError> {
    let mut groups = BTreeMap::<&str, Group>::new();
    for attr in attrs
        .iter()
        .filter(|a| matches!(a.name.as_str(), "disjoint" | "partition"))
    {
        if attr.name == "partition"
            && let [key, source, reserved, count] = attr.args.as_slice()
        {
            let name = ident(key)?;
            let group = groups.entry(name).or_default();
            let expected = literal(count)?;
            let base = resolve(tir, owner, reserved)?;
            if group.domain.replace(base[0].def).is_some() || group.expected.is_some() {
                return Err(invalid(attr.span, format!("duplicate partition {name}")));
            }
            let calls = super::sites::collect(tir, owner, source)?;
            if calls.len() != expected as usize {
                return Err(invalid(
                    source.span,
                    format!(
                        "partition {name} expected {expected} runtime predicates, found {}",
                        calls.len()
                    ),
                ));
            }
            group.patterns.extend(base);
            for arg in calls {
                group.patterns.extend(resolve(tir, owner, arg)?);
            }
            continue;
        }
        let [key, arg] = attr.args.as_slice() else {
            return Err(invalid(
                attr.span,
                format!("invalid @{} arguments", attr.name),
            ));
        };
        let name = ident(key)?;
        let group = groups.entry(name).or_default();
        if attr.name == "partition" {
            if group.domain.is_some() || group.expected.replace((literal(arg)?, arg.span)).is_some()
            {
                return Err(invalid(attr.span, format!("duplicate partition {name}")));
            }
        } else {
            group.predicates += 1;
            group.patterns.extend(resolve(tir, owner, arg)?);
        }
    }
    let mut budget = 1_000_000usize;
    let mut domains = BTreeMap::new();
    for (name, group) in groups {
        if let Some((expected, at)) = group.expected
            && group.predicates != expected as usize
        {
            return Err(invalid(
                at,
                format!(
                    "partition {name} expected {expected} predicates, found {}",
                    group.predicates
                ),
            ));
        }
        // A common reserved map identifies one word namespace. A predicate
        // may be used on several inputs, but distinct maps may never overlap.
        let domain = (group.domain, group.domain.is_none().then_some(name));
        domains
            .entry(domain)
            .or_insert_with(Vec::new)
            .extend(group.patterns.into_iter().map(|p| (name, p)));
    }
    for mut predicates in domains.into_values() {
        predicates.sort_by_key(|(key, p)| (p.name, *key));
        for (i, (name, a)) in predicates.iter().enumerate() {
            if cancelled() {
                return Err(invalid(a.declaration, "assembly cancelled"));
            }
            budget = budget
                .checked_sub(i)
                .ok_or_else(|| invalid(a.declaration, "predicate comparison budget exceeded"))?;
            for (other, b) in &predicates[..i] {
                if a.declaration == b.declaration || (name != other && a.def == b.def) {
                    continue;
                }
                let reason = if a.width != b.width {
                    format!("different word widths for {} and {}", a.name, b.name)
                } else if (a.value ^ b.value) & a.mask & b.mask == 0 {
                    format!(
                        "overlap in {name}: {} and {} both match {:#x}",
                        a.name,
                        b.name,
                        a.value | b.value
                    )
                } else {
                    continue;
                };
                return Err(CompileError::lowering_with_related(
                    TirError::InvalidAssembly { reason },
                    a.definition,
                    [
                        (b.definition, format!("other predicate {}", b.name)),
                        (a.declaration, format!("{} registered here", a.name)),
                        (b.declaration, format!("{} registered here", b.name)),
                    ],
                ));
            }
        }
    }
    Ok(())
}
