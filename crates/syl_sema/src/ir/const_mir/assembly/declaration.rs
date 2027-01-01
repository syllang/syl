use super::{StaticError, StaticEval};
use syl_hir::{
    DefId, HirCallable, HirDef, HirPath, HirPortDecl, HirSignatureGenericParam, HirSignatureParam,
    HirSignatureResultBinding,
};
use syl_span::Span;

/// Signature plus the two ends of this reference. DefId is local to TIR.
/// Only the canonical path is suitable for cross-session identification.
#[derive(Clone, Copy)]
#[non_exhaustive]
pub struct DeclarationRef<'tir> {
    def: &'tir HirDef,
    callable: &'tir HirCallable,
    at: Span,
    generics: &'tir [HirSignatureGenericParam],
    ports: &'tir [HirPortDecl],
}

impl std::fmt::Debug for DeclarationRef<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DeclarationRef")
            .field("path", self.path())
            .field("at", &self.at)
            .finish_non_exhaustive()
    }
}

impl<'tir> DeclarationRef<'tir> {
    pub fn def(&self) -> DefId {
        self.def.id
    }
    pub fn path(&self) -> &'tir HirPath {
        &self.def.canonical_path
    }
    pub fn at(&self) -> Span {
        self.at
    }
    pub fn definition(&self) -> Span {
        self.def.span
    }
    pub fn generics(&self) -> &'tir [HirSignatureGenericParam] {
        self.generics
    }
    pub fn ports(&self) -> &'tir [HirPortDecl] {
        self.ports
    }
    pub fn params(&self) -> &'tir [HirSignatureParam] {
        self.callable.params()
    }
    pub fn result(&self) -> Option<&'tir HirSignatureResultBinding> {
        self.callable.result()
    }
}

impl<'tir> StaticEval<'tir, '_> {
    /// Reserve a single placement of a cell. Multiple references to the
    /// same declaration consume separate instance slots.
    pub fn declaration(
        &mut self,
        def: DefId,
        at: Span,
    ) -> Result<DeclarationRef<'tir>, StaticError> {
        self.step(at)?;
        let hir = self.tir.hir();
        let callable = hir
            .callables()
            .get(&def)
            .ok_or(StaticError::InvalidDeclaration(at))?;
        let def = hir.def(def).ok_or(StaticError::InvalidDeclaration(at))?;
        let (generics, ports) = match callable {
            HirCallable::Cell(cell) => (&cell.generics, &cell.ports),
            HirCallable::Extern(cell) => (&cell.generics, &cell.ports),
            _ => return Err(StaticError::InvalidDeclaration(at)),
        };
        Self::charge(&mut self.remaining.instances, "instance", at)?;
        Ok(DeclarationRef {
            def,
            callable,
            at,
            generics,
            ports,
        })
    }
}
