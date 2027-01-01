//! Resolve structured names to their declaring type, independently of the
//! enclosing expression's result. Only identifier ranges become edit sites.
use super::{
    editor_api::check,
    ident_span::{self, contains},
    references::{self, Site, Target, add},
};
use crate::QueryError;
use syl_hir::{DefId, HirDesign, HirLocalKind, HirMemberKind};
use syl_sema::{HirAnalysis, HirFactId, TirAnalysis};
use syl_session::{AnalysisSnapshot, CancellationToken};
use syl_span::Span;
use syl_syntax::{AstNodeKind, token::TokenKind};

pub(super) fn member(design: &HirDesign, owner: DefId, name: &str, view: bool) -> Option<Target> {
    if let Some(item) = design.enums().get(&owner) {
        return item
            .variants
            .iter()
            .position(|v| v.name == name)
            .map(|i| Target::Variant(owner, i));
    }
    design
        .member_decls()
        .iter()
        .position(|m| {
            m.owner == owner
                && m.name == name
                && matches!(
                    (&m.kind, view),
                    (HirMemberKind::Field { .. }, false) | (HirMemberKind::View, true)
                )
        })
        .map(Target::Member)
}

/// TIR and HIR may have been aggregated separately. Use the canonical path
/// when carrying a type definition from one arena to the other.
pub(super) fn typed_receiver(
    design: &HirDesign,
    tir: &TirAnalysis,
    fact: HirFactId,
) -> Option<DefId> {
    let ty = tir.facts().types().ty(fact)?;
    let def = tir.design().hir().def(ty.definition()?)?;
    design
        .canonical_def_names()
        .get(&def.canonical_path)
        .copied()
}

pub(super) fn collect(
    snapshot: &AnalysisSnapshot,
    hir: &HirAnalysis,
    tir: Option<&TirAnalysis>,
    token: &CancellationToken,
    sites: &mut Vec<Site>,
) -> Result<(), QueryError> {
    let map = snapshot.source_map();
    let design = hir.design();
    for (i, m) in design.member_decls().iter().enumerate() {
        check(token)?;
        let span = ident_span::name_span(map, m.span, &m.name, false);
        if matches!(m.kind, HirMemberKind::ViewField { .. }) {
            if let Some(target) = member(design, m.owner, &m.name, false) {
                add(sites, target, span, false);
            }
        } else {
            add(sites, Target::Member(i), span, true);
        }
    }
    for (&id, item) in design.enums() {
        for (i, variant) in item.variants.iter().enumerate() {
            add(
                sites,
                Target::Variant(id, i),
                ident_span::name_span(map, variant.span, &variant.name, false),
                true,
            );
        }
    }
    for ty in design.type_refs() {
        if let Some((base, name)) = ty.ty.view_select()
            && let Some(owner) = design.type_def_for_mir_type(ty.owner, base)
            && let Some(target) = member(design, owner, name, true)
        {
            add(
                sites,
                target,
                ident_span::name_span(map, ty.span, name, true),
                false,
            );
        }
    }
    for field in design.field_accesses() {
        check(token)?;
        let typed = tir.and_then(|tir| {
            let expr = tir.design().hir().expr(field.base.id())?;
            (expr.span == field.base.span())
                .then(|| typed_receiver(design, tir, HirFactId::Expr(expr.id)))
                .flatten()
        });
        if let Some(owner) = typed.or_else(|| design.receiver_type(&field.base))
            && let Some(target) = member(design, owner, &field.field, false)
        {
            add(
                sites,
                target,
                ident_span::name_span(map, field.span, &field.field, true),
                false,
            );
        }
    }
    for file in snapshot.files() {
        if !design
            .defs()
            .iter()
            .any(|d| d.span.source == file.source_id())
        {
            continue;
        }
        let index = file.ast_node_index();
        for node in index.nodes().iter().filter(|n| {
            matches!(
                n.kind(),
                AstNodeKind::CallExpr | AstNodeKind::NamedExpr | AstNodeKind::PathPattern
            )
        }) {
            check(token)?;
            if node.kind() == AstNodeKind::CallExpr {
                if let Some(tir) = tir {
                    super::update::collect(snapshot, hir, tir, node.span(), sites);
                }
                continue;
            }
            let Some(parent) = node.parent().and_then(|id| index.record(id)) else {
                continue;
            };
            let tokens = ident_span::tokens(map, node.span());
            let Some(enclosing) = design.defs().iter().find(|d| contains(d.span, node.span()))
            else {
                continue;
            };
            let (owner, leaf) = match node.kind() {
                AstNodeKind::NamedExpr => {
                    let ty = design
                        .type_refs()
                        .iter()
                        .filter(|ty| {
                            ty.owner == enclosing.id
                                && contains(parent.span(), ty.span)
                                && ty.span.end <= node.span().start
                        })
                        .min_by_key(|ty| ty.span.start);
                    (
                        ty.and_then(|ty| design.resolved_type_def_for_ref(ty)),
                        tokens.first(),
                    )
                }
                // `.State.Idle` carries a type qualifier. A leading dot alone
                // uses the scrutinee type. A bare identifier binds a local.
                AstNodeKind::PathPattern if tokens.len() > 2 => {
                    let qualifier = &tokens[tokens.len() - 3];
                    let TokenKind::Ident(name) = &qualifier.kind else {
                        continue;
                    };
                    let owner = design.visible_def_ids(enclosing.id).into_iter().find(|id| {
                        design.enums().contains_key(id)
                            && design.def_name(*id) == Some(name.as_str())
                    });
                    (owner, tokens.last())
                }
                AstNodeKind::PathPattern => {
                    let Some(match_node) = parent.parent().and_then(|id| index.record(id)) else {
                        continue;
                    };
                    let expr = index
                        .nodes()
                        .iter()
                        .find(|n| n.parent() == Some(match_node.id()));
                    let owner = tir.and_then(|tir| {
                        let expr = expr?;
                        let id = tir
                            .design()
                            .hir()
                            .exprs()
                            .iter()
                            .find(|e| e.span == expr.span())?
                            .id;
                        typed_receiver(design, tir, HirFactId::Expr(id))
                    });
                    (
                        owner.filter(|id| design.enums().contains_key(id)),
                        tokens.last(),
                    )
                }
                _ => continue,
            };
            if let (Some(owner), Some(leaf)) = (owner, leaf)
                && let TokenKind::Ident(name) = &leaf.kind
                && let Some(target) = member(design, owner, name, false)
            {
                add(sites, target, Some(leaf.span), false);
            }
        }
    }
    Ok(())
}

pub(super) struct ExactName {
    pub span: Span,
    pub declaration: Span,
    pub description: String,
}

pub(super) fn exact(
    snapshot: &AnalysisSnapshot,
    hir: &HirAnalysis,
    tir: Option<&TirAnalysis>,
    cursor: Span,
    token: &CancellationToken,
) -> Result<Option<ExactName>, QueryError> {
    let mut sites = Vec::new();
    references::supplemental_sites(snapshot, hir, token, &mut sites)?;
    collect(snapshot, hir, tir, token, &mut sites)?;
    let Some(site) = references::at_cursor(&sites, cursor) else {
        return Ok(None);
    };
    let design = hir.design();
    let map = snapshot.source_map();
    let (decl, description) = match site.target {
        Target::Local(id) => {
            let Some(local) = design
                .local(id)
                .filter(|l| matches!(l.kind, HirLocalKind::Param))
            else {
                return Ok(None);
            };
            let Some(param) = design
                .callables()
                .get(&local.owner)
                .and_then(|c| c.params().iter().find(|p| p.name == local.name))
            else {
                return Ok(None);
            };
            let ty = param.ty.span();
            let label = map
                .file(ty.source)
                .and_then(|f| f.text().get(ty.start..ty.end))
                .unwrap_or("?");
            let direction: &str = param.direction.into();
            (
                ident_span::local_name_span(map, local),
                format!("{}: {direction} {label}", local.name),
            )
        }
        Target::Member(i) => {
            let m = &design.member_decls()[i];
            let mut text = format!("{} {}", m.kind.label(), m.name);
            if let Some(doc) = &m.doc {
                text.push_str("\n\n");
                text.push_str(doc);
            }
            (ident_span::name_span(map, m.span, &m.name, false), text)
        }
        Target::Variant(owner, i) => {
            let variant = &design.enums()[&owner].variants[i];
            (
                ident_span::name_span(map, variant.span, &variant.name, false),
                format!("{}.{}", design.enums()[&owner].name, variant.name),
            )
        }
        _ => return Ok(None),
    };
    Ok(decl.map(|declaration| ExactName {
        declaration,
        span: site.span,
        description,
    }))
}
