use super::{
    TirConstTerm, TirGenericArg, TirType, TypePhaseChecker, const_term::TirConstResolution, reset,
};
use crate::hir::HirDesign;
use syl_hir::{DefId, LocalId};

/// Only qualify names when ordinary labels would hide a difference already
/// established by the type checker. This also applies inside widths and arguments.
#[derive(Default)]
pub(super) struct TypeLabels<'a>(Option<&'a HirDesign>);

impl TypeLabels<'_> {
    fn name(&self, name: &str, def: Option<DefId>, local: Option<LocalId>) -> String {
        if let Some(hir) = self.0 {
            if let Some(def) = def.and_then(|id| hir.def(id)) {
                return def.canonical_path.display();
            }
            if let Some(owner) = local
                .and_then(|id| hir.local(id))
                .and_then(|local| hir.def(local.owner))
            {
                return owner.canonical_path.with_leaf(name).display();
            }
        }
        name.to_string()
    }

    pub(super) fn term(&self, term: &TirConstTerm) -> String {
        use TirConstTerm::*;
        match term {
            Unknown => "<unknown>".to_string(),
            NatLiteral(value) => value.to_string(),
            BoolLiteral(value) => value.to_string(),
            Named { name, resolution } => match resolution {
                Some(TirConstResolution::Def(id)) => self.name(name, Some(*id), None),
                Some(TirConstResolution::Local(id)) => self.name(name, None, Some(*id)),
                None => name.clone(),
            },
            Builtin { name, args } => format!(
                "{name}({})",
                args.iter()
                    .map(|arg| self.term(arg))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            Binary { op, left, right } => {
                format!(
                    "({} {} {})",
                    self.term(left),
                    <&'static str>::from(*op),
                    self.term(right)
                )
            }
            Expr { label } => label.clone(),
        }
    }

    pub(super) fn ty(&self, ty: &TirType) -> String {
        use TirType::*;
        match ty {
            Unknown => "<unknown>".to_string(),
            Nat => "nat".to_string(),
            Bool => "bool".to_string(),
            Bit => "Bit".to_string(),
            Clock { domain: None } => "Clock".to_string(),
            Clock {
                domain: Some(domain),
            } => format!("Clock<{}>", self.ty(domain)),
            Reset {
                domain,
                mode,
                polarity,
            } => reset::label(domain.as_deref().map(|ty| self.ty(ty)), *mode, *polarity),
            Domain => "Domain".to_string(),
            Str => "string".to_string(),
            UInt { width } => format!("UInt<{}>", self.term(width)),
            Bits { width } => format!("Bits<{}>", self.term(width)),
            SInt { width } => format!("SInt<{}>", self.term(width)),
            Array { len, elem } => format!("[{}; {}]", self.ty(elem), self.term(len)),
            View { base, view } => format!("{}.{view}", self.ty(base)),
            Named {
                name,
                def,
                generic,
                args,
                ..
            } => {
                let name = self.name(name, *def, *generic);
                if args.is_empty() {
                    return name;
                }
                let args = args
                    .iter()
                    .map(|arg| match arg {
                        TirGenericArg::Type(ty) => self.ty(ty),
                        TirGenericArg::Const(term) => self.term(term),
                    })
                    .collect::<Vec<_>>()
                    .join(", ");
                format!("{name}<{args}>")
            }
        }
    }
}

impl TypePhaseChecker {
    pub(in crate::tir) fn mismatch_labels(
        &self,
        expected: &TirType,
        actual: &TirType,
    ) -> (String, String) {
        let short = (expected.label(), actual.label());
        if short.0 != short.1 {
            return short;
        }
        let qualified = TypeLabels(Some(&self.hir));
        let (expected, actual) = (qualified.ty(expected), qualified.ty(actual));
        if expected == actual {
            // Recovery may have lost one of the bindings.
            return (expected, format!("a distinct type also named {actual}"));
        }
        (expected, actual)
    }
}
