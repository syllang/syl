use crate::{
    CompileError,
    const_eval::ConstValueElaborator,
    eir::{EirModule, EirParam, EirRawDesign},
    map_ir::MapIrProgram,
    program::{
        ElabCallable, ElabCallableItem, ElabExternCellItem, ElabProgram, ElabSignatureGenericParam,
    },
};
use std::cell::RefCell;
use std::collections::BTreeSet;
use syl_hir::DefId;

use super::Env;

#[non_exhaustive]
pub(crate) struct EirBuilder<'a, C>
where
    C: ConstValueElaborator + ?Sized,
{
    pub(crate) const_elaborator: &'a C,
    pub(crate) map_ir: &'a MapIrProgram,
    pub(crate) program: &'a ElabProgram,
    pub(super) constant_error: RefCell<Option<CompileError>>,
    // Expression lowering returns a value, so retain the first expanded
    // out-of-bounds access until the enclosing callable has been built.
    pub(super) bound_error: RefCell<Option<CompileError>>,
    /// Const item defs currently being inlined. A repeat is a language cycle.
    pub(super) const_cycle: RefCell<BTreeSet<DefId>>,
    /// Map defs currently being inlined. A repeat is a language cycle.
    pub(super) map_cycle: RefCell<BTreeSet<DefId>>,
}

#[non_exhaustive]
pub(crate) struct Elaborator<'a, C>
where
    C: ConstValueElaborator + ?Sized,
{
    program: &'a ElabProgram,
    const_elaborator: &'a C,
    map_ir: &'a MapIrProgram,
}

impl<'a, C> Elaborator<'a, C>
where
    C: ConstValueElaborator + ?Sized,
{
    pub(crate) fn new(
        program: &'a ElabProgram,
        const_elaborator: &'a C,
        map_ir: &'a MapIrProgram,
    ) -> Self {
        Self {
            program,
            const_elaborator,
            map_ir,
        }
    }

    pub(crate) fn build_raw_design(self) -> Result<EirRawDesign, CompileError> {
        let _map_ir_nodes = self.map_ir.len();
        EirBuilder::new(self.program, self.const_elaborator, self.map_ir).build_raw_design()
    }

    pub(crate) fn build_raw_module(
        self,
        canonical_path: &[String],
    ) -> Result<EirRawDesign, CompileError> {
        let _map_ir_nodes = self.map_ir.len();
        EirBuilder::new(self.program, self.const_elaborator, self.map_ir)
            .build_raw_module(canonical_path)
    }
}

impl<'a, C> EirBuilder<'a, C>
where
    C: ConstValueElaborator + ?Sized,
{
    pub(crate) fn new(
        program: &'a ElabProgram,
        const_elaborator: &'a C,
        map_ir: &'a MapIrProgram,
    ) -> Self {
        Self {
            const_elaborator,
            map_ir,
            program,
            constant_error: RefCell::default(),
            bound_error: RefCell::new(None),
            const_cycle: RefCell::new(BTreeSet::new()),
            map_cycle: RefCell::new(BTreeSet::new()),
        }
    }

    pub(crate) fn build_raw_design(&self) -> Result<EirRawDesign, CompileError> {
        let mut modules = Vec::new();
        for (owner, callable) in self.program.callables() {
            modules.push(self.build_callable_entry(*owner, callable)?);
        }
        let modules = EirModule::disambiguate(modules);
        Ok(EirRawDesign::new(modules))
    }

    pub(crate) fn build_raw_module(
        &self,
        canonical_path: &[String],
    ) -> Result<EirRawDesign, CompileError> {
        let Some(owner) = self.program.canonical_def_id(canonical_path) else {
            return Ok(EirRawDesign::new(Vec::new()));
        };
        let Some(callable) = self.program.callable_by_def(owner) else {
            return Ok(EirRawDesign::new(Vec::new()));
        };
        Ok(EirRawDesign::new(vec![
            self.build_callable_entry(owner, callable)?,
        ]))
    }

    fn build_callable_entry(
        &self,
        owner: DefId,
        callable: &ElabCallable,
    ) -> Result<EirModule, CompileError> {
        let module = match callable {
            ElabCallable::Cell(item) => self.build_callable(owner, item),
            ElabCallable::Extern(item) => self.build_extern(owner, item),
        };
        if let Some(error) = self.constant_error.take() {
            return Err(error);
        }
        module
    }

    fn build_callable(
        &self,
        owner: DefId,
        item: &ElabCallableItem,
    ) -> Result<EirModule, CompileError> {
        let mut env = Env::with_owner(owner);
        for generic in &item.generics {
            self.insert_generic(&mut env, generic);
        }
        let mut ports = Vec::new();
        for param in &item.params {
            let param_ty = param.ty.clone();
            self.add_port(
                &mut ports,
                &mut env,
                super::connections::PortSpec {
                    doc: param.doc.as_deref(),
                    name: &param.name,
                    dir: param.direction,
                    ty: &param_ty,
                    span: param.span,
                },
            )?;
        }
        if let Some(result) = &item.result {
            let result_ty = result.ty.clone();
            self.add_port(
                &mut ports,
                &mut env,
                super::connections::PortSpec {
                    doc: result.doc.as_deref(),
                    name: &result.name,
                    dir: crate::program::ElabPortDirection::Out,
                    ty: &result_ty,
                    span: result.span,
                },
            )?;
        }
        let params = self.generic_params(&env, &item.generics);
        let items = self.emit_body(&item.body, &mut env)?;
        if let Some(e) = self.bound_error.take() {
            return Err(e);
        }
        Ok(EirModule::new(&item.name, params, ports, items)
            .with_cdc_crossings(item.cdc_crossings.clone())
            .with_doc(item.doc.clone())
            .with_canonical_path(self.canonical_path(owner, &item.name))
            .with_origin(Some(env.origin(item.span).with_attrs(&item.attrs))))
    }

    fn build_extern(
        &self,
        owner: DefId,
        item: &ElabExternCellItem,
    ) -> Result<EirModule, CompileError> {
        let mut env = Env::with_owner(owner);
        for generic in &item.generics {
            self.insert_generic(&mut env, generic);
        }
        let mut ports = Vec::new();
        for param in &item.params {
            let param_ty = param.ty.clone();
            self.add_port(
                &mut ports,
                &mut env,
                super::connections::PortSpec {
                    doc: param.doc.as_deref(),
                    name: &param.name,
                    dir: param.direction,
                    ty: &param_ty,
                    span: param.span,
                },
            )?;
        }
        if let Some(result) = &item.result {
            let result_ty = result.ty.clone();
            self.add_port(
                &mut ports,
                &mut env,
                super::connections::PortSpec {
                    doc: result.doc.as_deref(),
                    name: &result.name,
                    dir: crate::program::ElabPortDirection::Out,
                    ty: &result_ty,
                    span: result.span,
                },
            )?;
        }
        let params = self.generic_params(&env, &item.generics);
        Ok(EirModule::new_extern(&item.name, params, ports)
            .with_cdc_crossings(item.cdc_crossings.clone())
            .with_doc(item.doc.clone())
            .with_canonical_path(self.canonical_path(owner, &item.name))
            .with_origin(Some(env.origin(item.span).with_attrs(&item.attrs))))
    }

    pub(super) fn canonical_path(&self, owner: DefId, name: &str) -> Vec<String> {
        self.program
            .canonical_path(owner)
            .map_or_else(|| vec![name.to_owned()], |path| path.segments().to_vec())
    }

    fn generic_params(&self, env: &Env, params: &[ElabSignatureGenericParam]) -> Vec<EirParam> {
        let mut out = Vec::new();
        for param in params {
            if self.is_domain_param(param) {
                continue;
            }
            if param.kind.is_none() {
                out.push(
                    EirParam::new(format!("{}_WIDTH", param.name), "1").with_doc(param.doc.clone()),
                );
                continue;
            }
            let default_expr = param.default.as_ref().map(|e| {
                let value = match self.elab_const_value(e, env) {
                    Ok(crate::const_eval::ConstValue::Nat(n)) => crate::eir::EirExpr::Int(n),
                    Ok(crate::const_eval::ConstValue::Bool(b)) => crate::eir::EirExpr::Bool(b),
                    _ => self.elab_expr(e, env),
                };
                (value, e.span())
            });
            let default = default_expr
                .as_ref()
                .map(|(e, _)| e.fact_key())
                .unwrap_or_else(|| {
                    if matches!(
                        param.kind.as_ref().and_then(|k| k.path_name()),
                        Some("string" | "Str")
                    ) {
                        "\"\"".into()
                    } else {
                        "1".into()
                    }
                });
            let mut formal = EirParam::new(&param.name, default).with_doc(param.doc.clone());
            formal.default_expr = default_expr;
            formal.is_bool =
                param.kind.as_ref().and_then(|ty| self.static_type_name(ty)) == Some("bool");
            out.push(formal);
        }
        out
    }

    pub(crate) fn is_domain_param(&self, param: &ElabSignatureGenericParam) -> bool {
        param
            .kind
            .as_ref()
            .is_some_and(|kind| kind.path_name().is_some_and(|name| name == "Domain"))
    }

    pub(crate) fn insert_generic(&self, env: &mut Env, param: &ElabSignatureGenericParam) {
        if let Some(kind) = &param.kind
            && matches!(
                self.static_type_name(kind),
                Some("nat" | "bool" | "string" | "Str")
            )
        {
            env.declare_static_name(&param.name);
            env.insert(
                &param.name,
                crate::eir::EirExpr::ident(&param.name),
                kind.clone(),
            );
        }
    }

    pub(crate) fn sanitize(&self, name: &str) -> String {
        name.chars()
            .map(|ch| {
                if ch.is_ascii_alphanumeric() || ch == '_' {
                    ch
                } else {
                    '_'
                }
            })
            .collect()
    }
}
