mod aggregate;
mod body;
mod cdc_attr;
mod cycles;
mod disconnect;
mod expr;
mod fn_body;
mod hardware;
mod initializer;
mod integer;
mod memory;
mod pattern;
mod returns;
mod static_expansion;
mod update;
mod views;

use super::consts::TirConstEnv;
use super::enum_layout;
use super::{BindingKind, BindingRef, HardwareBlockMode, Phase, TypePhaseChecker};
use crate::{
    CompileError,
    hir::{
        HirBundleItem, HirCallable, HirCallableItem, HirConstItem, HirEnumItem, HirExternCellItem,
        HirFnItem, HirInterfaceItem, HirMapItem, HirSignatureGenericParam, HirSignatureParam,
        HirSignatureResultBinding,
    },
};
use syl_hir::DefId;

impl TypePhaseChecker {
    pub(super) fn check_const(
        &mut self,
        owner: DefId,
        item: &HirConstItem,
        errors: &mut Vec<CompileError>,
    ) -> Result<(), CompileError> {
        self.record_def_binding(owner, BindingKind::Const);
        let before = errors.len();
        let valid = self.check_const_initializer(&item.value, errors)?;
        let natural = match &item.ty {
            Some(ty) => ty.path_name() == Some("nat"),
            None => self.infer_expr_type(owner, &item.value) == super::TirType::Nat,
        };
        if valid {
            let env = TirConstEnv::from_generics(owner, &[], self);
            Self::record_recoverable(errors, env.check_constant_arguments(&item.value, self));
            if natural {
                // A global that folds in const MIR never builds a selector tree.
                // Bound only expressions that could actually be emitted.
                if let Err(error) = self.check_static_expansion(&item.value, true)
                    && env.const_mir_value(&item.value, self).is_none()
                {
                    return Err(error);
                }
                Self::record_recoverable(errors, self.check_natural_value(&item.value, &env));
            }
        }
        if let Some(ty) = &item.ty
            && let Some(ty) =
                Self::record_recoverable(errors, self.type_from_mir_type_ref(owner, ty))
        {
            if valid {
                Self::record_recoverable(errors, self.check_hardware_type(&ty, &item.value));
            }
            if crate::tir::ScalarDomain::of(&ty).is_some() {
                self.record_const_type(&item.value, &ty)?;
            }
            self.record_binding_type(BindingRef::Def(owner), ty);
        } else if item.ty.is_none() {
            let inferred = self.infer_expr_type(owner, &item.value);
            if crate::tir::ScalarDomain::of(&inferred).is_some() {
                self.record_const_type(&item.value, &inferred)?;
            }
            self.record_binding_type(BindingRef::Def(owner), inferred);
        }
        if errors.len() == before
            && let Some(ty) = self
                .expr_types
                .get(&item.value.id())
                .and_then(|id| self.type_table.get(*id))
            && let Some(width @ 65..) = self.hardware_width(ty)
        {
            let env = TirConstEnv::from_generics(owner, &[], self);
            Self::record_recoverable(
                errors,
                env.check_wide_argument(
                    &item.value,
                    self,
                    width,
                    matches!(ty, super::TirType::SInt { .. }),
                ),
            );
        }
        Self::record_recoverable(errors, self.record_phase(&item.value, Phase::Const));
        Ok(())
    }

    pub(super) fn check_fn(
        &mut self,
        owner: DefId,
        item: &HirFnItem,
        errors: &mut Vec<CompileError>,
    ) -> Result<(), CompileError> {
        self.record_def_binding(owner, BindingKind::Const);
        self.check_params(owner, &item.params, errors)?;
        if let Some(ret_ty) = &item.ret_ty
            && let Some(ty) =
                Self::record_recoverable(errors, self.type_from_mir_type_ref(owner, &ret_ty.ty))
        {
            self.record_binding_type(BindingRef::Def(owner), ty);
        }
        // Unregistered sources can share byte offsets. Only this body's
        // diagnostics can account for one of its failing return values.
        let mut body_errors = Vec::new();
        let result = self.check_fn_body(owner, item, &mut body_errors);
        errors.extend(body_errors);
        result
    }

    pub(super) fn check_bundle(
        &mut self,
        owner: DefId,
        item: &HirBundleItem,
        errors: &mut Vec<CompileError>,
    ) -> Result<(), CompileError> {
        self.check_generics(owner, &item.generics, errors)?;
        self.check_field_declarations(owner, &item.name, &item.fields, errors);
        self.check_value_type_recursion(
            owner,
            &item.fields,
            crate::TirError::RecursiveBundle {
                name: item.name.clone(),
            },
            errors,
        );
        Ok(())
    }

    pub(super) fn check_enum(
        &mut self,
        owner: DefId,
        item: &HirEnumItem,
    ) -> Result<(), CompileError> {
        let values = enum_layout::resolve_enum_values(self, owner, item)?;
        self.enum_variant_values.extend(values);
        Ok(())
    }

    pub(super) fn check_interface(
        &mut self,
        owner: DefId,
        item: &HirInterfaceItem,
        errors: &mut Vec<CompileError>,
    ) -> Result<(), CompileError> {
        self.check_generics(owner, &item.generics, errors)?;
        let fields = self.check_field_declarations(owner, &item.name, &item.fields, errors);
        views::check(item, &fields, errors);
        Ok(())
    }

    pub(super) fn check_callable(
        &mut self,
        owner: DefId,
        callable: &HirCallable,
        errors: &mut Vec<CompileError>,
    ) -> Result<(), CompileError> {
        match callable {
            HirCallable::Cell(item) => self.check_callable_item(item, errors),
            HirCallable::Extern(item) => self.check_extern_module(owner, item, errors),
            _ => Ok(()),
        }
    }

    pub(super) fn check_callable_item(
        &mut self,
        item: &HirCallableItem,
        errors: &mut Vec<CompileError>,
    ) -> Result<(), CompileError> {
        let owner = self.current_owner()?;
        let before = errors.len();
        self.check_generics(owner, &item.generics, errors)?;
        self.check_params(owner, &item.params, errors)?;
        self.check_cdc_attrs(
            owner,
            &item.attrs,
            (&item.ports, item.result.as_ref()),
            errors,
        );
        if let Some(result) = &item.result {
            self.check_result(owner, result, errors)?;
        }
        let env = TirConstEnv::from_generics(owner, &item.generics, self);
        self.check_hardware_block(&item.body, &env, HardwareBlockMode::Normal, errors)?;
        if errors.len() == before {
            self.check_annotations(owner, item, errors);
        }
        Ok(())
    }

    pub(super) fn check_extern_module(
        &mut self,
        owner: DefId,
        item: &HirExternCellItem,
        errors: &mut Vec<CompileError>,
    ) -> Result<(), CompileError> {
        self.check_generics(owner, &item.generics, errors)?;
        self.check_params(owner, &item.params, errors)?;
        self.check_cdc_attrs(
            owner,
            &item.attrs,
            (&item.ports, item.result.as_ref()),
            errors,
        );
        if let Some(result) = &item.result {
            self.check_result(owner, result, errors)?;
        }
        Ok(())
    }

    pub(super) fn check_generics(
        &mut self,
        owner: DefId,
        generics: &[HirSignatureGenericParam],
        errors: &mut Vec<CompileError>,
    ) -> Result<(), CompileError> {
        for generic in generics {
            let Some(id) = Self::record_recoverable(
                errors,
                self.record_decl_local_binding(
                    &generic.name,
                    generic.id,
                    generic.span,
                    BindingKind::Generic,
                ),
            ) else {
                continue;
            };
            if let Some(kind) = &generic.kind
                && let Some(ty) =
                    Self::record_recoverable(errors, self.type_from_mir_type_ref(owner, kind))
            {
                if let Some(default) = &generic.default {
                    let valid = self.check_const_initializer(default, errors)?;
                    // A specialized call checks only the defaults it actually uses.
                    if valid && self.pending_specializations.is_none() {
                        let env = TirConstEnv::from_generics(owner, &[], self);
                        Self::record_recoverable(
                            errors,
                            self.check_default_arithmetic(default, &env, ty == super::TirType::Nat),
                        );
                    }
                    let actual = self.infer_expr_type(owner, default);
                    if actual != ty {
                        errors.push(CompileError::lowering_at(
                            crate::TirError::TypeMismatch {
                                expected: format!("generic default of kind {}", ty.label()),
                                actual: actual.label(),
                            },
                            default.span(),
                        ));
                    }
                }
                self.record_binding_type(BindingRef::Local(id), ty);
            }
            if let Some(value) = &generic.default
                && let Some(n) = self.nat_value(owner, value)
            {
                self.generic_defaults.insert(id, n);
            }
        }
        Ok(())
    }

    pub(super) fn check_params(
        &mut self,
        owner: DefId,
        params: &[HirSignatureParam],
        errors: &mut Vec<CompileError>,
    ) -> Result<(), CompileError> {
        for param in params {
            let Some(id) = Self::record_recoverable(
                errors,
                self.record_decl_local_binding(
                    &param.name,
                    param.id,
                    param.span,
                    BindingKind::Port,
                ),
            ) else {
                continue;
            };
            if let Some(ty) =
                Self::record_recoverable(errors, self.type_from_mir_type_ref(owner, &param.ty))
            {
                self.record_binding_type(BindingRef::Local(id), ty);
            }
        }
        Ok(())
    }

    pub(super) fn check_result(
        &mut self,
        owner: DefId,
        result: &HirSignatureResultBinding,
        errors: &mut Vec<CompileError>,
    ) -> Result<(), CompileError> {
        let Some(id) = Self::record_recoverable(
            errors,
            self.record_decl_local_binding(
                &result.name,
                result.id,
                result.span,
                BindingKind::Local,
            ),
        ) else {
            return Ok(());
        };
        if let Some(ty) =
            Self::record_recoverable(errors, self.type_from_mir_type_ref(owner, &result.ty))
        {
            self.record_binding_type(BindingRef::Local(id), ty);
        }
        Ok(())
    }

    pub(super) fn check_map(
        &mut self,
        owner: DefId,
        map: &HirMapItem,
        errors: &mut Vec<CompileError>,
    ) -> Result<(), CompileError> {
        self.record_def_binding(owner, BindingKind::Const);
        self.check_generics(owner, &map.generics, errors)?;
        self.check_params(owner, &map.params, errors)?;
        if let Some(ret_ty) = &map.ret_ty
            && let Some(ty) =
                Self::record_recoverable(errors, self.type_from_mir_type_ref(owner, &ret_ty.ty))
        {
            self.record_binding_type(BindingRef::Def(owner), ty);
        }
        let mut body_errors = Vec::new();
        let result = self.check_map_expr(&map.body, &mut body_errors);
        if result.is_ok()
            && map.body.span().start != map.body.span().end
            && let Some(expected) = self
                .binding_types
                .get(&BindingRef::Def(owner))
                .and_then(|id| self.type_table.get(*id))
        {
            let inferred = self.infer_expr_type(owner, &map.body);
            if let Some(invalid) = returns::first_mismatch(&map.body, Phase::Comb, &|expr| {
                let actual = self.infer_expr_type(owner, expr);
                self.hardware_value_compatible(owner, expected, &actual, expr)
            }) {
                self.report_return_mismatch(
                    expected,
                    (&map.body, inferred),
                    (invalid, Some(self.infer_expr_type(owner, invalid))),
                    &mut body_errors,
                );
            } else if !self.types_compatible_for_return(expected, &inferred, false) {
                // A literal-only result still needs the declared hardware width.
                // Typed branches already checked their arms against that width.
                Self::record_recoverable(
                    &mut body_errors,
                    self.check_hardware_type(expected, &map.body),
                );
            }
        }
        errors.extend(body_errors);
        result
    }
}

#[cfg(test)]
mod tests;
