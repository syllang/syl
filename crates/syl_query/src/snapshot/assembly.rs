//! Attributes precede their cell, outside lexical lookup. Resolve only the
//! endpoint argument, and keep the independent resource key out of a rename.
use super::{
    ident_span,
    references::{Site, Target},
};
use crate::{CompletionItem, CompletionItemKind};
use syl_hir::{DefId, HirCallable, HirDesign, HirExprNode, HirLocal, HirPortDirection, HirStmt};
use syl_sema::{HirAnalysis, HirFactId, SemanticResolution};
use syl_session::AnalysisSnapshot;
use syl_span::Span;

struct Segment<'a> {
    span: Span,
    choices: Vec<&'a HirLocal>,
}

fn ports(
    design: &HirDesign,
    owner: DefId,
    dir: HirPortDirection,
) -> impl Iterator<Item = &HirLocal> {
    design.callables()[&owner]
        .params()
        .iter()
        .filter(move |p| p.direction == dir)
        .filter_map(|p| design.local(p.id?))
}

fn segments<'a>(
    snapshot: &AnalysisSnapshot,
    hir: &'a HirAnalysis,
    cursor: Option<Span>,
) -> Vec<Segment<'a>> {
    let design = hir.design();
    let mut out = Vec::new();
    for (&owner, callable) in design.callables() {
        let HirCallable::Cell(cell) = callable else {
            continue;
        };
        for attr in &cell.attrs {
            let dir = match attr.name.as_str() {
                "offer" => HirPortDirection::In,
                "request" => HirPortDirection::Out,
                _ => continue,
            };
            let Some(arg) = attr.args.get(1) else {
                continue;
            };
            if cursor.is_some_and(|pos| !ident_span::contains(arg.span, pos)) {
                continue;
            }
            let mut choices: Vec<_> = ports(design, owner, dir).collect();
            let mut places = Vec::new();
            for stmt in &cell.body.stmts {
                match stmt {
                    HirStmt::Signal {
                        id: Some(local), ..
                    } => {
                        choices.extend(design.local(*local));
                    }
                    HirStmt::Let {
                        id: Some(local),
                        name,
                        value: Some(value),
                        ..
                    } => {
                        let HirExprNode::Place { callee, args, .. } = &value.node else {
                            continue;
                        };
                        let mut callee = callee.as_ref();
                        if let HirExprNode::GenericApp { callee: inner, .. } = &callee.node {
                            callee = inner
                        }
                        let Some(SemanticResolution::Def(id)) =
                            hir.resolution().get(HirFactId::Expr(callee.id()))
                        else {
                            continue;
                        };
                        if design.callables().contains_key(&id) {
                            choices.extend(design.local(*local));
                            places.push((name, id, args));
                        }
                    }
                    _ => (),
                }
            }
            if let HirExprNode::Field { base, field } = &arg.node {
                out.push(Segment {
                    span: base.span,
                    choices,
                });
                let HirExprNode::Ident(instance) = &base.node else {
                    continue;
                };
                let Some((_, id, args)) = places.into_iter().find(|(name, _, _)| *name == instance)
                else {
                    continue;
                };
                let Some(span) =
                    ident_span::name_span(snapshot.source_map(), arg.span, field, true)
                else {
                    continue;
                };
                let opposite = if dir == HirPortDirection::In {
                    HirPortDirection::Out
                } else {
                    HirPortDirection::In
                };
                let choices = ports(design, id, opposite)
                    .filter(|l| args.iter().any(|a| a.name.as_deref() == Some(&l.name)))
                    .collect();
                out.push(Segment { span, choices });
            } else {
                out.push(Segment {
                    span: arg.span,
                    choices,
                });
            }
        }
    }
    out
}

fn resolve(snapshot: &AnalysisSnapshot, segment: Segment<'_>) -> Option<Site> {
    let Segment { span, choices } = segment;
    let name = snapshot
        .source_map()
        .file(span.source)?
        .text()
        .get(span.start..span.end)?;
    let mut matches = choices.into_iter().filter(|l| l.name == name);
    let local = matches.next()?;
    matches.next().is_none().then_some(Site {
        target: Target::Local(local.id),
        span,
        declaration: false,
    })
}

pub(super) fn collect(snapshot: &AnalysisSnapshot, hir: &HirAnalysis, out: &mut Vec<Site>) {
    out.extend(
        segments(snapshot, hir, None)
            .into_iter()
            .filter_map(|s| resolve(snapshot, s)),
    );
}

fn segment_at<'a>(
    snapshot: &AnalysisSnapshot,
    hir: &'a HirAnalysis,
    cursor: Span,
) -> Option<Segment<'a>> {
    segments(snapshot, hir, Some(cursor))
        .into_iter()
        .find(|s| ident_span::contains(s.span, cursor))
}

pub(super) fn definition(
    snapshot: &AnalysisSnapshot,
    hir: &HirAnalysis,
    cursor: Span,
) -> Option<Span> {
    let site = resolve(snapshot, segment_at(snapshot, hir, cursor)?)?;
    let Target::Local(id) = site.target else {
        return None;
    };
    ident_span::local_name_span(snapshot.source_map(), hir.design().local(id)?)
}

pub(super) fn complete(
    snapshot: &AnalysisSnapshot,
    hir: &HirAnalysis,
    cursor: Span,
) -> Option<Vec<CompletionItem>> {
    let segment = segment_at(snapshot, hir, cursor)?;
    Some(
        segment
            .choices
            .into_iter()
            .map(|local| CompletionItem {
                label: local.name.clone(),
                kind: CompletionItemKind::Field,
                detail: Some("assembly endpoint".to_owned()),
                insert_text: None,
            })
            .collect(),
    )
}
