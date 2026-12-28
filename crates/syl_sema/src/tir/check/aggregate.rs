use super::TypePhaseChecker;
use crate::{
    CompileError, TirError,
    hir::{HirFieldDecl, HirNamedExpr},
    tir::TirType,
};
use std::collections::{BTreeMap, btree_map::Entry};
use syl_hir::{DefId, HirDesign, MirTypeRef};
use syl_span::Span;

impl TypePhaseChecker {
    pub(super) fn check_field_declarations<'a>(
        &self,
        owner: DefId,
        name: &str,
        fields: &'a [HirFieldDecl],
        errors: &mut Vec<CompileError>,
    ) -> BTreeMap<&'a str, Span> {
        let names = check_field_names(
            name,
            fields.iter().map(|f| (f.name.as_str(), f.span)),
            errors,
        );
        for field in fields {
            Self::record_recoverable(errors, self.type_from_mir_type_ref(owner, &field.ty));
        }
        names
    }

    // Only the field names are common to hardware and elaboration literals.
    // Each caller still checks field values under its own typing rules.
    // Borrow the declaration types from the HIR so callers can keep checking
    // nested expressions without scanning the record again for every value.
    pub(super) fn check_aggregate_literal<'a>(
        hir: &'a HirDesign,
        ty: &TirType,
        fields: &[HirNamedExpr],
        span: Span,
        errors: &mut Vec<CompileError>,
    ) -> BTreeMap<&'a str, &'a MirTypeRef> {
        let Some(declarations) = ty.definition().and_then(|def| {
            hir.bundles()
                .get(&def)
                .map(|item| &item.fields)
                .or_else(|| hir.structs().get(&def).map(|item| &item.fields))
        }) else {
            if !matches!(ty, TirType::Unknown) {
                errors.push(CompileError::lowering_at(
                    TirError::InvalidElaborationExpression,
                    span,
                ));
            }
            return BTreeMap::new();
        };
        let label = ty.label();
        let provided = check_field_names(
            &label,
            fields.iter().map(|f| (f.name.as_str(), f.span())),
            errors,
        );
        let mut declared = BTreeMap::new();
        let mut missing = None;
        for field in declarations {
            if provided.contains_key(field.name.as_str()) {
                declared.entry(field.name.as_str()).or_insert(&field.ty);
            } else if missing.is_none() {
                missing = Some(field);
            }
            if missing.is_some() && declared.len() == provided.len() {
                break;
            }
        }
        for field in fields {
            if !declared.contains_key(field.name.as_str()) {
                errors.push(CompileError::lowering_at(
                    TirError::UnknownAggregateField {
                        ty: label.clone(),
                        field: field.name.clone(),
                    },
                    name_span(&field.name, field.span()),
                ));
            }
        }
        // Omitted fields all point at the same literal. Report the first in
        // declaration order so wide records produce one omission per literal.
        if let Some(field) = missing {
            errors.push(CompileError::lowering_at(
                TirError::MissingAggregateField {
                    ty: label,
                    field: field.name.clone(),
                },
                span,
            ));
        }
        declared
    }
}

// Field spans start at the identifier and include the type or initializer.
fn name_span(name: &str, span: Span) -> Span {
    Span::new_in(
        span.source,
        span.start,
        span.start.saturating_add(name.len()).min(span.end),
    )
}

pub(super) fn check_field_names<'a>(
    ty: impl std::fmt::Display,
    fields: impl Iterator<Item = (&'a str, Span)>,
    errors: &mut Vec<CompileError>,
) -> BTreeMap<&'a str, Span> {
    let mut seen = BTreeMap::new();
    for (field, span) in fields {
        let span = name_span(field, span);
        match seen.entry(field) {
            Entry::Vacant(entry) => {
                entry.insert(span);
            }
            Entry::Occupied(first) => errors.push(CompileError::lowering_with_related(
                TirError::DuplicateAggregateField {
                    ty: ty.to_string(),
                    field: field.to_owned(),
                },
                span,
                [(*first.get(), format!("first occurrence of {field}"))],
            )),
        }
    }
    seen
}
