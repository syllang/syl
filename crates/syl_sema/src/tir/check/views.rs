use super::aggregate::check_field_names;
use crate::{CompileError, TirError, hir::HirInterfaceItem};
use std::collections::{BTreeMap, btree_map::Entry};
use syl_span::Span;

pub(super) fn check(
    item: &HirInterfaceItem,
    fields: &BTreeMap<&str, Span>,
    errors: &mut Vec<CompileError>,
) {
    let start = errors.len();
    let mut views = BTreeMap::new();
    for view in &item.views {
        match views.entry(view.name.as_str()) {
            Entry::Vacant(slot) => {
                slot.insert(view.name_span);
            }
            Entry::Occupied(first) => errors.push(CompileError::lowering_with_related(
                TirError::DuplicateView {
                    interface: item.name.clone(),
                    view: view.name.clone(),
                },
                view.name_span,
                [(*first.get(), "first declaration of this view".into())],
            )),
        }

        // A view selects a subset of the interface. Its fields may be
        // declared later, and each view has its own set of directions.
        let members = check_field_names(
            format_args!("{}.{}", item.name, view.name),
            view.fields.iter().map(|f| (f.name.as_str(), f.name_span)),
            errors,
        );
        for (member, span) in members {
            if !fields.contains_key(member) {
                errors.push(CompileError::lowering_with_related(
                    TirError::UnknownAggregateField {
                        ty: item.name.clone(),
                        field: member.to_owned(),
                    },
                    span,
                    [(
                        view.name_span,
                        format!(
                            "view {} can only expose fields declared in interface {}",
                            view.name, item.name
                        ),
                    )],
                ));
            }
        }
    }
    // Duplicate detection and lookup visit members in different orders.
    errors[start..].sort_by_key(|error| error.diagnostic().span);
}
