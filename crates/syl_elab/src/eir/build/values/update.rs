//! One lowering for map and cell expressions. The TIR checker guarantees
//! that paths are disjoint, so no replacement can observe another.
use super::{EirBuilder, EirExpr, Env};
use crate::{
    eir::{EirItem, EirPlace, EirSignalActivity},
    mir::MirTypeRef,
};
use std::collections::BTreeMap;
use syl_span::Span;

#[derive(Default)]
struct Projection<'a> {
    value: Option<EirExpr>,
    fields: BTreeMap<&'a str, Self>,
}

impl<C: crate::const_eval::ConstValueElaborator + ?Sized> EirBuilder<'_, C> {
    pub(in crate::eir::build) fn bundle_update<'a>(
        &self,
        span: Span,
        (base, ty): (EirExpr, Option<MirTypeRef>),
        changes: impl Iterator<Item = (Option<&'a str>, EirExpr)>,
        env: &Env,
    ) -> EirExpr {
        let Some(ty) = ty else {
            return EirExpr::unsupported("unresolved update base type");
        };
        let mut root = Projection::default();
        for (name, value) in changes {
            let Some(path) = name else {
                return EirExpr::unsupported("missing update field");
            };
            let mut current = &mut root;
            for segment in path.split('.') {
                current = current.fields.entry(segment).or_default();
            }
            current.value = Some(value);
        }
        let base = self.shared_base(span, base, &ty, env);
        self.rebuild_bundle(&base, &ty, root, env)
    }

    // Materialize an expression before taking its slices. Both the normal
    // lowering and the dependency pass visit the same update. Reuse the net
    // only within this block, with the same width and substituted operands.
    fn shared_base(&self, span: Span, base: EirExpr, ty: &MirTypeRef, env: &Env) -> EirExpr {
        if matches!(base, EirExpr::Ident(_)) {
            return base;
        }
        let width = self.width_bound(env.owner, ty);
        for (signal, drive) in env.update_bases.borrow().iter() {
            if let EirItem::Signal {
                name,
                width: previous,
                origin,
                ..
            } = signal
                && origin.span() == span
                && previous == &width
                && let EirItem::Drive { rhs, .. } = drive
                && rhs == &base
            {
                return EirExpr::ident(name);
            }
        }
        let mut reads = BTreeMap::new();
        self.collect_eir_value_read_places(&base, env, &mut reads);
        let name = env.update_label();
        let signal = EirItem::Signal {
            name: name.clone(),
            domain: self.port_domain(ty),
            width,
            activity: EirSignalActivity::Required,
            origin: env.origin(span),
        };
        let drive = EirItem::Drive {
            lhs: EirPlace::Ident(name.clone()),
            rhs: base,
            reads: reads.into_values().collect(),
            origin: env.origin(span),
        };
        env.update_bases.borrow_mut().push((signal, drive));
        EirExpr::ident(name)
    }

    fn rebuild_bundle(
        &self,
        old: &EirExpr,
        ty: &MirTypeRef,
        mut update: Projection<'_>,
        env: &Env,
    ) -> EirExpr {
        let Some(bundle) = self.bundle_for_type(env.owner, ty) else {
            return EirExpr::unsupported("update requires a bundle");
        };
        let mut parts = Vec::with_capacity(bundle.fields.len());
        for field in &bundle.fields {
            let change = update.fields.remove(field.name.as_str());
            let part = match change {
                Some(Projection {
                    value: Some(value), ..
                }) => self.aggregate_part(ty, &field.ty, value, env),
                other => {
                    let Some(previous) = self.bundle_field_ref(env.owner, old, ty, &field.name)
                    else {
                        return EirExpr::unsupported("unresolved update projection");
                    };
                    if let Some(nested) = other {
                        let child = self.subst_field_type(env.owner, ty, &field.ty);
                        self.rebuild_bundle(&previous, &child, nested, env)
                    } else {
                        previous
                    }
                }
            };
            parts.push(part);
        }
        if !update.fields.is_empty() {
            return EirExpr::unsupported("update contains an unknown field");
        }
        EirExpr::Concat(parts)
    }
}
