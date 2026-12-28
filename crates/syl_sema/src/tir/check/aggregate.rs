use super::TypePhaseChecker;
use crate::{CompileError, TirError, hir::HirFieldDecl};
use std::collections::{BTreeMap, btree_map::Entry};
use syl_hir::DefId;
use syl_span::Span;

impl TypePhaseChecker {
    pub(super) fn check_field_declarations(
        &self,
        owner: DefId,
        name: &str,
        fields: &[HirFieldDecl],
        errors: &mut Vec<CompileError>,
    ) {
        check_field_names(
            name,
            fields.iter().map(|f| (f.name.as_str(), f.span)),
            errors,
        );
        for field in fields {
            Self::record_recoverable(errors, self.type_from_mir_type_ref(owner, &field.ty));
        }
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

fn check_field_names<'a>(
    ty: &str,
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
                    ty: ty.to_owned(),
                    field: field.to_owned(),
                },
                span,
                [(*first.get(), format!("first occurrence of {field}"))],
            )),
        }
    }
    seen
}
