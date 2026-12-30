//! Completion must also work in the short window where a dot or opening
//! parenthesis has been typed but the containing expression cannot parse yet.
use super::{
    ident_span::{self, contains},
    members::typed_receiver,
    signature_help::{active_call, generic_arguments_end, resolve_callee},
};
use crate::{CompletionItem, CompletionItemKind};
use syl_hir::{DefId, HirDesign, HirMemberKind, HirViewDirection};
use syl_sema::{ActualFormalBinder, HirAnalysis, HirFactId, TirAnalysis, tir::TirType};
use syl_session::{AnalysisSnapshot, DocumentUri};
use syl_span::Span;
use syl_syntax::token::{Token, TokenKind as K};

fn item(label: &str, detail: impl Into<String>) -> CompletionItem {
    CompletionItem {
        label: label.into(),
        kind: CompletionItemKind::Field,
        detail: Some(detail.into()),
        insert_text: None,
    }
}

pub(super) fn complete(
    snapshot: &AnalysisSnapshot,
    uri: &DocumentUri,
    hir: &HirAnalysis,
    tir: Option<&TirAnalysis>,
    cursor: Span,
) -> Option<Vec<CompletionItem>> {
    let file = snapshot.file_by_uri(uri)?;
    let source = snapshot.source_map().file(cursor.source)?.text();
    let tokens = ident_span::tokens(
        snapshot.source_map(),
        Span::new_in(cursor.source, 0, source.len()),
    );
    let end = tokens.partition_point(|t| t.span.start < cursor.start);
    let prefix = &tokens[..end];
    let mut cut = end;
    if prefix
        .last()
        .is_some_and(|t| matches!(t.kind, K::Ident(_)) && t.span.end >= cursor.start)
    {
        cut -= 1;
    }
    let design = hir.design();
    let module = file.module_path();
    if let Some(items) = super::update::complete((snapshot, hir, tir), module, &tokens, cut, cursor)
    {
        return Some(items);
    }
    if cut > 1 && tokens[cut - 1].kind == K::Dot {
        let base = &tokens[..cut - 1];
        let receiver = receiver(hir, tir, module, base, cursor)?;
        return Some(fields(snapshot, design, receiver));
    }
    let (open, callee) = active_call(prefix)?;
    if callee == 0
        || !matches!(tokens[callee - 1].kind, K::KwPlace | K::KwInplace)
        || !matches!(tokens.get(cut.checked_sub(1)?)?.kind, K::LParen | K::Comma)
    {
        return None;
    }
    let def = resolve_callee(hir, &tokens, callee, cursor, module)?;
    let callable = design.callables().get(&def)?;
    let mut binder = ActualFormalBinder::new(callable.params());
    let callee_name = design.def_name(def)?;
    for (label, span) in placement_arguments(&tokens, open, cut)? {
        // A malformed or duplicate argument does not invalidate earlier
        // bindings. The compiler diagnoses it independently of completion.
        let _ = binder.resolve(callee_name, label, span);
    }
    Some(
        callable
            .params()
            .iter()
            .filter(|p| !binder.is_used(&p.name))
            .map(|p| {
                let dir: &str = p.direction.into();
                let mut result = item(&p.name, format!("{dir} {}", text(snapshot, p.ty.span())));
                result.insert_text = Some(format!("{}: ", p.name));
                result
            })
            .collect(),
    )
}

// Split only top-level arguments. The parser may not have a complete call
// yet, so keep scanning past an empty slot to include labels on its right.
fn placement_arguments(
    tokens: &[Token],
    open: usize,
    cut: usize,
) -> Option<Vec<(Option<&str>, Span)>> {
    let mut args = Vec::new();
    let mut start = open + 1;
    let mut i = start;
    let mut depth = 0usize;
    let mut at_slot = false;
    loop {
        let kind = tokens.get(i).map(|t| &t.kind);
        match kind {
            Some(K::Lt) => {
                if let Some(close) = generic_arguments_end(tokens, i) {
                    i = close;
                }
            }
            Some(K::LParen | K::LBrace | K::LBracket) => depth += 1,
            Some(K::RParen | K::RBrace | K::RBracket) if depth > 0 => depth -= 1,
            Some(K::Comma) if depth > 0 => {}
            None | Some(K::Comma | K::RParen | K::RBrace | K::RBracket) => {
                at_slot |= start == cut;
                let arg = &tokens[start..i];
                if let Some(first) = arg.first() {
                    let label = match (&first.kind, arg.get(1).map(|t| &t.kind)) {
                        (K::Ident(name), Some(K::Colon)) => Some(name.as_str()),
                        _ => None,
                    };
                    let partial =
                        start == cut && arg.len() == 1 && matches!(first.kind, K::Ident(_));
                    if !partial {
                        args.push((label, first.span));
                    }
                }
                if kind != Some(&K::Comma) {
                    break;
                }
                start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    at_slot.then_some(args)
}

pub(super) fn text(snapshot: &AnalysisSnapshot, span: Span) -> &str {
    snapshot
        .source_map()
        .file(span.source)
        .and_then(|f| f.text().get(span.start..span.end))
        .unwrap_or("?")
}

pub(super) struct Receiver {
    pub(super) id: DefId,
    view: Option<String>,
    is_type: bool,
}

pub(super) fn receiver(
    hir: &HirAnalysis,
    tir: Option<&TirAnalysis>,
    module: &[String],
    base: &[Token],
    cursor: Span,
) -> Option<Receiver> {
    let design = hir.design();
    let end = base.last()?.span.end;
    let mut i = base.len() - 1;
    if base[i].kind == K::Gt {
        let mut depth = 1;
        while depth > 0 {
            i = i.checked_sub(1)?;
            match base[i].kind {
                K::Gt => depth += 1,
                K::Lt => depth -= 1,
                _ => {}
            }
        }
        i = i.checked_sub(1)?;
    }
    let name = match &base[i].kind {
        K::Ident(name) => Some(name),
        _ => None,
    };
    let owner = design.defs().iter().find(|d| contains(d.span, cursor));
    let local = design
        .locals()
        .iter()
        .filter(|l| {
            Some(&l.name) == name
                && Some(l.owner) == owner.map(|d| d.id)
                && l.span.start < base[i].span.start
        })
        .max_by_key(|l| l.span.start);
    if let Some(tir) = tir {
        let typed = tir.design().hir();
        let fact = typed
            .exprs()
            .iter()
            .filter(|e| e.span.source == cursor.source && e.span.end == end)
            .min_by_key(|e| e.span.start)
            .map(|e| HirFactId::Expr(e.id))
            .or_else(|| {
                local.and_then(|l| {
                    typed
                        .locals()
                        .iter()
                        .find(|t| t.span == l.span && t.name == l.name)
                        .map(|t| HirFactId::Local(t.id))
                })
            });
        if let Some(fact) = fact
            && let Some(id) = typed_receiver(design, tir, fact)
        {
            let view = match tir.facts().types().ty(fact)? {
                TirType::View { view, .. } => Some(view.clone()),
                _ => None,
            };
            return Some(Receiver {
                id,
                view,
                is_type: false,
            });
        }
    }
    if let Some(local) = local
        && let Some(ty) = design
            .type_refs()
            .iter()
            .filter(|t| t.owner == local.owner && contains(local.span, t.span))
            .max_by_key(|t| t.span.end - t.span.start)
    {
        return Some(Receiver {
            id: design.resolved_type_def_for_ref(ty)?,
            view: ty.ty.view_select().map(|(_, v)| v.to_owned()),
            is_type: false,
        });
    }
    // A partially typed body can be recovered as an error item. Restrict
    // recovery to the containing signature and resolve types through imports.
    let name = name?;
    let start = base
        .iter()
        .rposition(|t| matches!(t.kind, K::KwCell | K::KwFn | K::KwMap))
        .unwrap_or(0);
    for j in (start..i).rev() {
        if !matches!(&base[j].kind,K::Ident(n) if n==name) || base[j + 1].kind != K::Colon {
            continue;
        }
        let mut ty = j + 2;
        if matches!(base.get(ty)?.kind, K::KwIn | K::KwOut | K::KwInOut) {
            ty += 1;
        }
        let id = resolve_callee(hir, base, ty, cursor, module)?;
        let view = base[ty..i]
            .windows(2)
            .take_while(|pair| {
                !matches!(
                    pair[0].kind,
                    K::Comma | K::RParen | K::LBrace | K::Eq | K::ColonEq
                )
            })
            .find_map(|pair| match (&pair[0].kind, &pair[1].kind) {
                (K::Dot, K::Ident(v)) => Some(v.clone()),
                _ => None,
            });
        return Some(Receiver {
            id,
            view,
            is_type: false,
        });
    }
    let id = resolve_callee(hir, base, i, cursor, module)?;
    Some(Receiver {
        id,
        view: None,
        is_type: true,
    })
}

fn fields(
    snapshot: &AnalysisSnapshot,
    design: &HirDesign,
    receiver: Receiver,
) -> Vec<CompletionItem> {
    let id = receiver.id;
    if let Some(e) = design.enums().get(&id) {
        return e.variants.iter().map(|v| item(&v.name, &e.name)).collect();
    }
    let interface = design.interfaces().get(&id);
    if let Some(interface) = interface
        && receiver.is_type
    {
        return interface
            .views
            .iter()
            .map(|v| item(&v.name, "view"))
            .collect();
    }
    design
        .member_decls()
        .iter()
        .filter(|m| m.owner == id)
        .filter_map(|m| {
            let HirMemberKind::Field { ty } = &m.kind else {
                return None;
            };
            let direction =
                if let (Some(interface), Some(view)) = (interface, receiver.view.as_ref()) {
                    let field = interface
                        .views
                        .iter()
                        .find(|v| v.name == *view)?
                        .fields
                        .iter()
                        .find(|f| f.name == m.name)?;
                    match field.direction {
                        HirViewDirection::In => "in (read) ",
                        HirViewDirection::Out => "out (write) ",
                        _ => "inout (read/write) ",
                    }
                } else {
                    ""
                };
            Some(item(
                &m.name,
                format!("{direction}{}", text(snapshot, ty.span())),
            ))
        })
        .collect()
}
