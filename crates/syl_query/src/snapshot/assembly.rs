//! Attributes precede their cell, outside lexical lookup. Resolve only the
//! endpoint argument, and keep the independent resource key out of a rename.
use super::{
    ident_span,
    references::{Site, Target},
};
use crate::{CompletionItem, CompletionItemKind};
use syl_hir::{HirCallable, HirDesign, HirLocal, HirLocalKind, HirPortDirection};
use syl_session::AnalysisSnapshot;
use syl_span::Span;

fn endpoints(hir: &HirDesign) -> impl Iterator<Item = (Span, Vec<&HirLocal>)> {
    hir.callables().iter().flat_map(move |(owner, callable)| {
        let attrs = match callable {
            HirCallable::Cell(cell) => cell.attrs.as_slice(),
            _ => &[],
        };
        attrs.iter().filter_map(move |attr| {
            let dir = match attr.name.as_str() {
                "offer" => HirPortDirection::In,
                "request" => HirPortDirection::Out,
                _ => return None,
            };
            let span = attr.args.get(1)?.span;
            let choices = hir
                .locals()
                .iter()
                .filter(|local| {
                    local.owner == *owner
                        && match local.kind {
                            HirLocalKind::Param => callable
                                .params()
                                .iter()
                                .any(|p| p.name == local.name && p.direction == dir),
                            HirLocalKind::Signal => true,
                            _ => false,
                        }
                })
                .collect();
            Some((span, choices))
        })
    })
}

fn sites<'a>(
    snapshot: &'a AnalysisSnapshot,
    hir: &'a HirDesign,
) -> impl Iterator<Item = Site> + 'a {
    endpoints(hir).filter_map(move |(span, choices)| {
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
    })
}

pub(super) fn collect(snapshot: &AnalysisSnapshot, hir: &HirDesign, out: &mut Vec<Site>) {
    out.extend(sites(snapshot, hir));
}

pub(super) fn definition(
    snapshot: &AnalysisSnapshot,
    hir: &HirDesign,
    cursor: Span,
) -> Option<Span> {
    let site = sites(snapshot, hir).find(|s| ident_span::contains(s.span, cursor))?;
    let Target::Local(id) = site.target else {
        return None;
    };
    ident_span::local_name_span(snapshot.source_map(), hir.local(id)?)
}

pub(super) fn complete(hir: &HirDesign, cursor: Span) -> Option<Vec<CompletionItem>> {
    let (_, choices) = endpoints(hir).find(|(span, _)| ident_span::contains(*span, cursor))?;
    Some(
        choices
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
