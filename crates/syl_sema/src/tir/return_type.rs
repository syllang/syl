//! Resolve formal parameters and results through the same call-site bindings.
use super::{TirGenericArg, TirType, TypePhaseChecker, consts::TirConstEnv};
use crate::{CompileError, TirError};
use std::collections::BTreeMap;
use syl_hir::{
    DefId, HirBodyExpr, HirCallable, HirExprNode, HirSignatureGenericParam, LocalId, MirTypeRef,
};

pub(super) struct ReturnTypeResolver<'a> {
    checker: &'a TypePhaseChecker,
    call_owner: DefId,
    callee_def: DefId,
    callee: &'a HirBodyExpr,
}

impl<'a> ReturnTypeResolver<'a> {
    pub(super) fn new(
        checker: &'a TypePhaseChecker,
        call_owner: DefId,
        callee_def: DefId,
        callee: &'a HirBodyExpr,
    ) -> Self {
        Self {
            checker,
            call_owner,
            callee_def,
            callee,
        }
    }

    pub(super) fn resolve(&self) -> Option<TirType> {
        let ty = if let Some(map) = self.checker.hir.maps().get(&self.callee_def) {
            &map.ret_ty.as_ref()?.ty
        } else {
            &self
                .checker
                .hir
                .callables()
                .get(&self.callee_def)?
                .result()?
                .ty
        };
        self.checker
            .instantiated_type(
                self.callee_def,
                ty,
                &self.generic_bindings().unwrap_or_default(),
            )
            .ok()
    }

    // An unbound, bare underscore is an explicit request for the declared
    // value default. Keep any existing symbol named "_" as an ordinary argument.
    fn use_default(
        &self,
        generic: &HirSignatureGenericParam,
        arg: &MirTypeRef,
    ) -> Result<bool, CompileError> {
        use super::{TirConstTerm, type_system::TirConstTermResolver};
        if !matches!(arg.path(), Some([name]) if name == "_")
            || !matches!(
                TirConstTermResolver::new(self.checker, self.call_owner).resolve_mir_type_ref(arg),
                TirConstTerm::Named {
                    resolution: None,
                    ..
                }
            )
        {
            return Ok(false);
        }
        if self.checker.hir.callables().contains_key(&self.callee_def)
            && generic.default.is_some()
            && matches!(
                generic.kind.as_ref().and_then(MirTypeRef::path_name),
                Some("nat" | "bool")
            )
        {
            return Ok(true);
        }
        Err(CompileError::lowering_at(
            TirError::TypeMismatch {
                expected: format!("an explicit argument for {}", generic.name),
                actual: "unbound _ (requires a cell parameter with a nat or bool default)".into(),
            },
            arg.span(),
        ))
    }

    pub(super) fn generic_bindings(
        &self,
    ) -> Result<BTreeMap<LocalId, TirGenericArg>, CompileError> {
        let generics = self.checker.signature_generics(self.callee_def);
        let inferred = self
            .checker
            .extension_method_call(self.call_owner, self.callee)
            .filter(|call| call.method == self.callee_def)
            .map(|call| call.inferred_args)
            .unwrap_or_default();
        let args = self.callee_generic_args().unwrap_or_default();
        if args.len() > generics.len() {
            return Err(CompileError::lowering_at(
                TirError::TypeMismatch {
                    expected: format!("{} generic arguments", generics.len()),
                    actual: args.len().to_string(),
                },
                self.callee.span(),
            ));
        }
        use super::{
            TirConstTerm,
            consts::{TirConstKind, TirConstValue},
        };
        let mut env = TirConstEnv::from_generics(self.callee_def, generics, self.checker);
        let mut bindings = BTreeMap::<LocalId, TirGenericArg>::new();
        for (index, generic) in generics.iter().enumerate() {
            let Some(id) = generic.id else { continue };
            let value = if let Some(arg) = args.get(index)
                && !self.use_default(generic, arg)?
            {
                self.checker
                    .checked_generic_arg(self.call_owner, generic, arg)?
            } else if let Some(value) = inferred.get(index) {
                value.clone()
            } else if let Some(default) = &generic.default {
                self.checker.check_default_arithmetic(
                    default,
                    &env,
                    generic.kind.as_ref().and_then(MirTypeRef::path_name) == Some("nat"),
                )?;
                if let Some(n) = env.const_nat_value(default, self.checker) {
                    TirGenericArg::Const(TirConstTerm::NatLiteral(n))
                } else if let Some(b) = env.const_bool_value(default, self.checker) {
                    TirGenericArg::Const(TirConstTerm::BoolLiteral(b))
                } else if let HirExprNode::Ident(name) = &default.node
                    && let Some(previous) = generics[..index]
                        .iter()
                        .find(|p| p.name == *name)
                        .and_then(|p| p.id)
                    && let Some(bound) = bindings.get(&previous)
                {
                    bound.clone()
                } else if generic.kind.as_ref().and_then(MirTypeRef::path_name) == Some("nat")
                    && let Some(term) =
                        super::type_system::TirConstTermResolver::new(self.checker, self.callee_def)
                            .nat_argument(default)
                {
                    term.check_expanded_size(&bindings, default.span())?;
                    let term = term.substitute(&bindings);
                    if term.invalid_dimension() {
                        return Err(CompileError::lowering_at(
                            TirError::TypeMismatch {
                                expected: format!(
                                    "representable natural default for {}",
                                    generic.name
                                ),
                                actual: term.label(),
                            },
                            default.span(),
                        ));
                    }
                    TirGenericArg::Const(term)
                } else {
                    continue;
                }
            } else {
                return Err(CompileError::lowering_at(
                    TirError::TypeMismatch {
                        expected: format!("generic argument {}", generic.name),
                        actual: "missing argument".into(),
                    },
                    self.callee.span(),
                ));
            };
            if let TirGenericArg::Const(term) = &value {
                match self.checker.evaluated_const_term(term) {
                    TirConstTerm::NatLiteral(n) => {
                        env = env.with_local_binding(
                            id,
                            TirConstKind::Nat,
                            Some(TirConstValue::Nat(n)),
                        )
                    }
                    TirConstTerm::BoolLiteral(b) => {
                        env = env.with_local_binding(
                            id,
                            TirConstKind::Bool,
                            Some(TirConstValue::Bool(b)),
                        )
                    }
                    _ => {}
                }
            }
            bindings.insert(id, value);
        }
        Ok(bindings)
    }

    fn callee_generic_args(&self) -> Option<&[MirTypeRef]> {
        let mut current = self.callee;
        loop {
            match &current.node {
                HirExprNode::GenericApp { args, .. } => return Some(args),
                HirExprNode::Group(inner) => current = inner,
                _ => return None,
            }
        }
    }
}

impl TypePhaseChecker {
    pub(super) fn signature_generics(&self, def: DefId) -> &[HirSignatureGenericParam] {
        match self.hir.callables().get(&def) {
            Some(HirCallable::Cell(item)) => &item.generics,
            Some(HirCallable::Extern(item)) => &item.generics,
            _ => self
                .hir
                .maps()
                .get(&def)
                .map(|item| &item.generics)
                .or_else(|| self.hir.interfaces().get(&def).map(|item| &item.generics))
                .or_else(|| self.hir.bundles().get(&def).map(|item| &item.generics))
                .or_else(|| self.hir.structs().get(&def).map(|item| &item.generics))
                .map(Vec::as_slice)
                .unwrap_or_default(),
        }
    }
}
