//! Update labels refer to fields of the first argument, not lexical names.
use super::{
    ident_span,
    member_completion::{receiver, text},
    members::member,
    references::{Site, add},
    signature_help::{active_call, generic_arguments_end, resolve_callee},
};
use crate::{CompletionItem, CompletionItemKind};
use syl_hir::{DefId, HirDesign};
use syl_sema::{HirAnalysis, HirFactId, TirAnalysis, tir::TirType};
use syl_session::AnalysisSnapshot;
use syl_span::Span;
use syl_syntax::token::{Token, TokenKind as K};

// Keep the fully instantiated receiver across each dot. Map only the
// resulting owner into the index's HIR arena for member lookup.
#[derive(Clone)]
struct Projection<'a> {
    owner: DefId,
    typed: Option<(&'a TirAnalysis, TirType)>,
}

impl<'a> Projection<'a> {
    fn typed(design: &HirDesign, tir: &'a TirAnalysis, ty: TirType) -> Option<Self> {
        let def = tir.design().hir().def(ty.definition()?)?;
        let owner = *design.canonical_def_names().get(&def.canonical_path)?;
        Some(Self {
            owner,
            typed: Some((tir, ty)),
        })
    }

    fn base(design: &HirDesign, tir: &'a TirAnalysis, tokens: &[Token]) -> Option<Self> {
        let span = tokens.first()?.span.join(tokens.last()?.span);
        let expr = tir.design().hir().exprs().iter().find(|e| e.span == span)?;
        let ty = tir.facts().types().ty(HirFactId::Expr(expr.id))?;
        Self::typed(design, tir, ty.clone())
    }

    fn child(&self, design: &HirDesign, name: &str) -> Option<Self> {
        if let Some((tir, ty)) = &self.typed {
            return Self::typed(design, tir, tir.design().project_field(ty, name)?);
        }
        let bundle = design.bundles().get(&self.owner)?;
        let decl = bundle.fields.iter().find(|f| f.name == name)?;
        let owner = design.type_def_for_mir_type(self.owner, &decl.ty)?;
        Some(Self { owner, typed: None })
    }
}

// Top-level argument boundaries, including the slot currently being edited.
fn arguments(tokens: &[Token], open: usize) -> Vec<std::ops::Range<usize>> {
    let mut result = Vec::new();
    let mut depth = 0;
    let mut start = open + 1;
    let mut i = start;
    while i < tokens.len() {
        match tokens[i].kind {
            K::Lt => {
                if let Some(end) = generic_arguments_end(tokens, i) {
                    i = end;
                }
            }
            K::LParen | K::LBrace | K::LBracket => depth += 1,
            K::RParen | K::RBrace | K::RBracket if depth > 0 => depth -= 1,
            K::RParen | K::RBrace | K::RBracket => break,
            K::Comma if depth == 0 => {
                result.push(start..i);
                start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    result.push(start..i);
    result
}

fn path(tokens: &[Token]) -> Option<Vec<&str>> {
    let mut fields = Vec::new();
    for (index, token) in tokens.iter().enumerate() {
        match &token.kind {
            K::Ident(field) if index % 2 == 0 => fields.push(field.as_str()),
            K::Dot if index % 2 == 1 => {}
            _ => return None,
        }
    }
    Some(fields)
}

pub(super) fn complete(
    (snapshot, hir, tir): (&AnalysisSnapshot, &HirAnalysis, Option<&TirAnalysis>),
    module: &[String],
    tokens: &[Token],
    cut: usize,
    cursor: Span,
) -> Option<Vec<CompletionItem>> {
    let (open, callee) = active_call(&tokens[..cut])?;
    if !matches!(&tokens[callee].kind,K::Ident(name) if name=="update")
        || resolve_callee(hir, tokens, callee, cursor, module).is_some()
    {
        return None;
    }
    let ranges = arguments(tokens, open);
    let (base, rest) = ranges.split_first()?;
    let slot = rest.iter().find(|r| r.start <= cut && cut <= r.end)?;
    let prefix = path(&tokens[slot.start..cut])?;
    let design = hir.design();
    let mut projection = tir
        .and_then(|tir| Projection::base(design, tir, &tokens[base.clone()]))
        .or_else(|| {
            let owner = receiver(hir, tir, module, &tokens[..base.end], cursor)?.id;
            Some(Projection { owner, typed: None })
        })?;
    for field in &prefix {
        projection = projection.child(design, field)?;
    }
    let id = projection.owner;
    let mut used = Vec::new();
    for arg in rest.iter().filter(|r| *r != slot) {
        let arg = &tokens[arg.clone()];
        if let Some(colon) = arg.iter().position(|t| t.kind == K::Colon)
            && let Some(done) = path(&arg[..colon])
        {
            if prefix.starts_with(&done) {
                return Some(Vec::new());
            }
            if let Some([field, ..]) = done.strip_prefix(prefix.as_slice()) {
                used.push(*field);
            }
        }
    }
    Some(
        design
            .bundles()
            .get(&id)?
            .fields
            .iter()
            .filter(|field| !used.contains(&field.name.as_str()))
            .map(|field| CompletionItem {
                label: field.name.clone(),
                kind: CompletionItemKind::Field,
                detail: Some(text(snapshot, field.ty.span()).into()),
                insert_text: Some(format!("{}: ", field.name)),
            })
            .collect(),
    )
}

pub(super) fn collect(
    snapshot: &AnalysisSnapshot,
    hir: &HirAnalysis,
    tir: &TirAnalysis,
    span: Span,
    sites: &mut Vec<Site>,
) {
    if !snapshot
        .source_map()
        .file(span.source)
        .and_then(|file| file.text().get(span.start..span.end))
        .is_some_and(|source| source.starts_with("update"))
    {
        return;
    }
    let tokens = ident_span::tokens(snapshot.source_map(), span);
    if !matches!(tokens.first().map(|t|&t.kind),Some(K::Ident(name)) if name=="update")
        || !matches!(tokens.get(1).map(|t| &t.kind), Some(K::LParen))
    {
        return;
    }
    let design = hir.design();
    // A user map called update continues to own its named parameters.
    if design.exprs().iter().any(|e| {
        e.span == tokens[0].span
            && matches!(
                hir.resolution().get(HirFactId::Expr(e.id)),
                Some(syl_sema::SemanticResolution::Def(_) | syl_sema::SemanticResolution::Local(_))
            )
    }) {
        return;
    }
    let ranges = arguments(&tokens, 1);
    let Some((base, rest)) = ranges.split_first() else {
        return;
    };
    let Some(root) = Projection::base(design, tir, &tokens[base.clone()]) else {
        return;
    };
    for arg in rest {
        let arg = &tokens[arg.clone()];
        let Some(colon) = arg.iter().position(|t| t.kind == K::Colon) else {
            continue;
        };
        let Some(fields) = path(&arg[..colon]) else {
            continue;
        };
        let mut projection = root.clone();
        for (field, token) in fields.into_iter().zip(arg.iter().step_by(2)) {
            let Some(target) = member(design, projection.owner, field, false) else {
                break;
            };
            add(sites, target, Some(token.span), false);
            let Some(inner) = projection.child(design, field) else {
                break;
            };
            projection = inner;
        }
    }
}
