use super::super::{BindingKind, BindingRef, TirGenericArg, TirType, TypePhaseChecker};
use crate::{
    CompileError, TirError,
    hir::{HirFieldDecl, HirSignatureGenericParam, HirStructItem, resolve::HirResolution},
};
use std::collections::{BTreeMap, VecDeque};
use syl_hir::{DefId, LocalId};

pub(super) const MAX_TYPE_EXPANSION_DEPTH: usize = 64;
type StructExpansionKey = (DefId, Vec<TirGenericArg>);

impl TypePhaseChecker {
    pub(in crate::tir) fn check_constants(&mut self, errors: &mut Vec<CompileError>) {
        // Block locals in a forward reference must be typed before its users.
        // Count edges once, including repeated references to the same constant.
        let hir = self.hir.clone();
        if hir.consts().is_empty() {
            return;
        }
        let mut remaining: BTreeMap<_, usize> = hir.consts().keys().map(|&id| (id, 0)).collect();
        let mut users = BTreeMap::<DefId, Vec<DefId>>::new();
        for expr in hir.exprs() {
            if let Some(count) = remaining.get_mut(&expr.owner)
                && let Some(HirResolution::Def(dep)) = hir.expr_resolutions().get(&expr.id)
                && hir.consts().contains_key(dep)
            {
                *count += 1;
                users.entry(*dep).or_default().push(expr.owner);
            }
        }
        let mut ready: VecDeque<_> = remaining
            .iter()
            .filter_map(|(&id, &n)| (n == 0).then_some(id))
            .collect();
        let mut diagnostics = BTreeMap::<DefId, Vec<CompileError>>::new();
        while let Some(owner) = ready.pop_front() {
            self.current_owner = Some(owner);
            self.current_owner_span = hir.defs().get(owner.get()).map(|def| def.span);
            let item_errors = diagnostics.entry(owner).or_default();
            if let Err(error) = self.check_const(owner, &hir.consts()[&owner], item_errors) {
                item_errors.push(error);
            }
            for user in users.remove(&owner).unwrap_or_default() {
                let count = remaining.get_mut(&user).expect("registered constant");
                *count -= 1;
                if *count == 0 {
                    ready.push_back(user);
                }
            }
        }
        // Report in source order. Each remaining owner depends on a cycle.
        for (&owner, item) in hir.consts() {
            if let Some(item_errors) = diagnostics.remove(&owner) {
                errors.extend(item_errors);
            } else {
                // Later users must not try to infer through a rejected alias cycle.
                self.record_def_binding(owner, BindingKind::Const);
                if item.ty.is_none() {
                    self.record_binding_type(BindingRef::Def(owner), TirType::Unknown);
                }
                errors.push(CompileError::lowering_at(
                    TirError::ConstCycle {
                        name: item.name.clone(),
                    },
                    item.value.span(),
                ));
            }
        }
    }

    pub(in crate::tir) fn check_struct(
        &mut self,
        owner: DefId,
        item: &HirStructItem,
        errors: &mut Vec<CompileError>,
    ) -> Result<(), CompileError> {
        self.check_generics(owner, &item.generics, errors)?;
        self.check_field_declarations(owner, &item.name, &item.fields, errors);
        self.check_value_type_recursion(
            owner,
            &item.fields,
            TirError::RecursiveStruct {
                name: item.name.clone(),
            },
            errors,
        );
        Ok(())
    }

    pub(super) fn check_value_type_recursion(
        &self,
        owner: DefId,
        fields: &[HirFieldDecl],
        error: TirError,
        errors: &mut Vec<CompileError>,
    ) {
        for field in fields {
            let Ok(ty) = self.type_from_mir_type_ref(owner, &field.ty) else {
                continue;
            };
            let mut stack = vec![(owner, Vec::new())];
            if self.recursive_value_type(&ty, &mut stack) {
                errors.push(CompileError::lowering_at(error.clone(), field.span));
            }
        }
    }

    fn recursive_value_type(&self, ty: &TirType, stack: &mut Vec<StructExpansionKey>) -> bool {
        match ty {
            TirType::Array { elem, .. } | TirType::View { base: elem, .. } => {
                self.recursive_value_type(elem, stack)
            }
            TirType::Named {
                def: Some(def),
                args,
                ..
            } => {
                let Some((fields, generics)) = self.value_type_fields(*def) else {
                    return false;
                };
                if stack.len() >= MAX_TYPE_EXPANSION_DEPTH
                    || stack.first().is_some_and(|(root, _)| root == def)
                    || stack
                        .iter()
                        .any(|(active, active_args)| active == def && active_args == args)
                {
                    return true;
                }
                let bindings: BTreeMap<LocalId, TirGenericArg> = generics
                    .iter()
                    .zip(args)
                    .filter_map(|(generic, arg)| Some((generic.id?, arg.clone())))
                    .collect();
                stack.push((*def, args.clone()));
                let recursive = fields.iter().any(|field| {
                    self.type_from_mir_type_ref(*def, &field.ty)
                        .ok()
                        .is_some_and(|ty| {
                            self.recursive_value_type(&ty.substitute(&bindings), stack)
                        })
                });
                stack.pop();
                recursive
            }
            _ => false,
        }
    }

    fn value_type_fields(
        &self,
        def: DefId,
    ) -> Option<(&[HirFieldDecl], &[HirSignatureGenericParam])> {
        self.hir
            .structs()
            .get(&def)
            .map(|item| (item.fields.as_slice(), item.generics.as_slice()))
            .or_else(|| {
                self.hir
                    .bundles()
                    .get(&def)
                    .map(|item| (item.fields.as_slice(), item.generics.as_slice()))
            })
    }
}
