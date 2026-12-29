//! Scalar domains retained when lowering typed constants to const MIR.
use super::{BindingRef, PackedWidthResolver, TirDesign, TirType};
use crate::tir::TirConstTerm;
use std::{
    collections::BTreeMap,
    sync::{Arc, OnceLock},
};
use syl_hir::{DefId, ExprId, HirExprNode, MirTypeRef, resolution::HirResolution};

#[derive(Clone, Copy)]
pub(crate) enum ScalarDomain {
    Natural,
    Word { width: Option<u64>, signed: bool },
}

impl ScalarDomain {
    pub(crate) fn negative_pattern(ty: &TirType, magnitude: u64) -> Option<u64> {
        let TirType::SInt {
            width: TirConstTerm::NatLiteral(width @ 1..=64),
        } = ty
        else {
            return None;
        };
        Some(magnitude.wrapping_neg() & (u64::MAX >> (64 - width)))
    }

    pub(crate) fn of(ty: &TirType) -> Option<Self> {
        let width = match ty {
            TirType::Bit => Some(1),
            TirType::SInt { width } | TirType::UInt { width } | TirType::Bits { width } => {
                match width {
                    TirConstTerm::NatLiteral(width) => Some(*width),
                    _ => None,
                }
            }
            _ => return None,
        };
        Some(Self::Word {
            width,
            signed: matches!(ty, TirType::SInt { .. }),
        })
    }
}

// A named width may depend on a software function or bits_of. Retain the
// resolved term and evaluate it lazily, under the same cycle guard as layout
// queries. A parameter's default is not a specialization.
struct DeferredWord {
    term: TirConstTerm,
    signed: bool,
    domain: OnceLock<ScalarDomain>,
}

enum WordType {
    Known(ScalarDomain),
    Deferred(Arc<DeferredWord>),
}

pub(super) struct WordTypes {
    expressions: BTreeMap<ExprId, WordType>,
    bindings: BTreeMap<BindingRef, WordType>,
}

impl WordTypes {
    pub(super) fn new(tir: &TirDesign) -> Self {
        let mut deferred = BTreeMap::new();
        let mut word = |id| {
            let ty = tir.type_table.get(id)?;
            let domain = ScalarDomain::of(ty)?;
            let ScalarDomain::Word {
                width: None,
                signed,
            } = domain
            else {
                return Some(WordType::Known(domain));
            };
            let term = match ty {
                TirType::SInt { width } | TirType::UInt { width } | TirType::Bits { width } => {
                    width
                }
                _ => return None,
            };
            let layout = deferred.entry(id).or_insert_with(|| {
                Arc::new(DeferredWord {
                    term: term.clone(),
                    signed,
                    domain: OnceLock::new(),
                })
            });
            Some(WordType::Deferred(Arc::clone(layout)))
        };
        Self {
            expressions: tir
                .expr_types
                .iter()
                .filter_map(|(&id, &ty)| Some((id, word(ty)?)))
                .collect(),
            bindings: tir
                .binding_types
                .iter()
                .filter_map(|(&id, &ty)| Some((id, word(ty)?)))
                .collect(),
        }
    }
}

impl PackedWidthResolver {
    fn word_domain(&self, ty: &WordType) -> ScalarDomain {
        match ty {
            WordType::Known(domain) => *domain,
            WordType::Deferred(word) => *word.domain.get_or_init(|| {
                let width = match self.layout_checker().evaluated_const_term(&word.term) {
                    TirConstTerm::NatLiteral(n) => Some(n),
                    _ => None,
                };
                ScalarDomain::Word {
                    width,
                    signed: word.signed,
                }
            }),
        }
    }

    fn declared_scalar(&self, def: DefId, ty: &MirTypeRef) -> Option<ScalarDomain> {
        if ty.array().is_some() {
            return None;
        }
        let signed = match ty.type_name()? {
            "Bit" | "Bits" | "UInt" => false,
            "SInt" => true,
            _ => return None,
        };
        Some(ScalarDomain::Word {
            width: self.width(def, ty),
            signed,
        })
    }

    pub(crate) fn parameter_domain(&self, def: DefId, index: usize) -> Option<ScalarDomain> {
        self.declared_scalar(def, &self.0.fns().get(&def)?.params.get(index)?.ty)
    }

    pub(crate) fn result_domain(&self, def: DefId) -> Option<ScalarDomain> {
        self.declared_scalar(def, &self.0.fns().get(&def)?.ret_ty.as_ref()?.ty)
    }

    fn binding_domain(&self, binding: BindingRef) -> Option<ScalarDomain> {
        self.2
            .bindings
            .get(&binding)
            .map(|word| self.word_domain(word))
    }

    fn annotated_domain(&self, id: ExprId) -> Option<ScalarDomain> {
        self.2
            .expressions
            .get(&id)
            .map(|word| self.word_domain(word))
    }

    pub(crate) fn assigned_domain(&self, id: ExprId) -> Option<ScalarDomain> {
        self.annotated_domain(id).or_else(|| {
            let HirResolution::Def(def) = self.0.expr_resolutions().get(&id)? else {
                return None;
            };
            self.binding_domain(BindingRef::Def(*def))
                .or_else(|| self.declared_scalar(*def, self.0.consts().get(def)?.ty.as_ref()?))
        })
    }

    pub(crate) fn expression_domain(&self, id: ExprId) -> Option<ScalarDomain> {
        match self.0.expr_resolutions().get(&id) {
            Some(HirResolution::Def(def)) if self.0.consts().contains_key(def) => {
                self.constant_domain(*def)
            }
            Some(HirResolution::Local(local)) => self.binding_domain(BindingRef::Local(*local)),
            _ => self.annotated_domain(id),
        }
    }

    fn constant_domain(&self, mut def: DefId) -> Option<ScalarDomain> {
        // The lowerers inline aliases. The initializer at the end of the
        // chain must still run in its own domain before any caller conversion.
        for _ in 0..=self.0.consts().len() {
            let item = self.0.consts().get(&def)?;
            let mut value = &item.value;
            while let HirExprNode::Group(inner) = &value.node {
                value = inner;
            }
            if matches!(value.node, HirExprNode::Ident(_))
                && let Some(HirResolution::Def(next)) = self.0.expr_resolutions().get(&value.id())
            {
                def = *next;
                continue;
            }
            if let Some(domain @ ScalarDomain::Word { width: Some(_), .. }) =
                self.binding_domain(BindingRef::Def(def))
            {
                return Some(domain);
            }
            return item
                .ty
                .as_ref()
                .and_then(|ty| self.declared_scalar(def, ty))
                .or(Some(ScalarDomain::Natural));
        }
        None
    }
}
