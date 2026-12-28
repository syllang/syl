#[cfg(test)]
use super::TirDesign;
use super::{BindingRef, TypePhaseChecker};
use crate::hir::resolve::HirResolution;
use crate::ir::mir::MirTypeRef;
use crate::{CompileError, TirError};
use crate::{
    hir::view::HirDesignViewExt,
    hir::{HirBodyExpr, HirDefKind, HirExprNode},
};
use syl_hir::{DefId, LocalId};
use syl_syntax::BinaryOp;

pub(in crate::tir) mod compat;
mod const_term;
mod dimensions;
mod id;
mod kind;
mod reset;
mod table;
pub use reset::{TirResetMode, TirResetPolarity};

pub use const_term::TirConstTerm;
pub(super) use const_term::TirConstTermResolver;
pub use id::TypeId;
pub use table::TirTypeTable;

#[derive(Clone, Debug)]
#[non_exhaustive]
pub enum TirType {
    Unknown,
    Nat,
    Bool,
    Bit,
    Clock {
        domain: Option<Box<TirType>>,
    },
    Reset {
        domain: Option<Box<TirType>>,
        mode: TirResetMode,
        polarity: TirResetPolarity,
    },
    Domain,
    Str,
    UInt {
        width: TirConstTerm,
    },
    Bits {
        width: TirConstTerm,
    },
    SInt {
        width: TirConstTerm,
    },
    Array {
        len: TirConstTerm,
        elem: Box<TirType>,
    },
    View {
        base: Box<TirType>,
        view: String,
    },
    Named {
        name: String,
        def: Option<DefId>,
        generic: Option<LocalId>,
        kind: Option<HirDefKind>,
        args: Vec<TirGenericArg>,
    },
}

impl PartialEq for TirType {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Unknown, Self::Unknown)
            | (Self::Nat, Self::Nat)
            | (Self::Bool, Self::Bool)
            | (Self::Bit, Self::Bit)
            | (Self::Domain, Self::Domain)
            | (Self::Str, Self::Str) => true,
            (Self::Clock { domain: left }, Self::Clock { domain: right }) => left == right,
            (
                Self::Reset {
                    domain: left,
                    mode: lm,
                    polarity: lp,
                },
                Self::Reset {
                    domain: right,
                    mode: rm,
                    polarity: rp,
                },
            ) => left == right && lm == rm && lp == rp,
            (Self::UInt { width: left }, Self::UInt { width: right }) => left == right,
            (Self::Bits { width: left }, Self::Bits { width: right }) => left == right,
            (Self::SInt { width: left }, Self::SInt { width: right }) => left == right,
            (
                Self::Array {
                    len: left_len,
                    elem: left_elem,
                },
                Self::Array {
                    len: right_len,
                    elem: right_elem,
                },
            ) => left_len == right_len && left_elem == right_elem,
            (
                Self::View {
                    base: left_base,
                    view: left_view,
                },
                Self::View {
                    base: right_base,
                    view: right_view,
                },
            ) => left_base == right_base && left_view == right_view,
            (
                Self::Named {
                    def: left_def,
                    generic: left_generic,
                    args: left_args,
                    ..
                },
                Self::Named {
                    def: right_def,
                    generic: right_generic,
                    args: right_args,
                    ..
                },
            ) => {
                if left_def.is_some() || right_def.is_some() {
                    return left_def == right_def && left_args == right_args;
                }
                if left_generic.is_some() || right_generic.is_some() {
                    return left_generic == right_generic && left_args == right_args;
                }
                false
            }
            _ => false,
        }
    }
}

impl Eq for TirType {}

#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum TirGenericArg {
    Type(Box<TirType>),
    Const(TirConstTerm),
}

impl TirGenericArg {
    pub(crate) fn remap_ids(
        &self,
        def_of: &impl Fn(DefId) -> Option<DefId>,
        local_of: &impl Fn(LocalId) -> Option<LocalId>,
    ) -> Self {
        match self {
            Self::Type(ty) => Self::Type(Box::new(ty.remap_ids(def_of, local_of))),
            Self::Const(term) => Self::Const(term.remap_ids(def_of, local_of)),
        }
    }

    fn label(&self) -> String {
        match self {
            Self::Type(ty) => ty.label(),
            Self::Const(term) => term.label(),
        }
    }
}

impl TirType {
    pub(crate) fn remap_ids(
        &self,
        def_of: &impl Fn(DefId) -> Option<DefId>,
        local_of: &impl Fn(LocalId) -> Option<LocalId>,
    ) -> Self {
        match self {
            Self::Clock { domain } => Self::Clock {
                domain: domain
                    .as_ref()
                    .map(|domain| Box::new(domain.remap_ids(def_of, local_of))),
            },
            Self::Reset {
                domain,
                mode,
                polarity,
            } => Self::Reset {
                mode: *mode,
                polarity: *polarity,
                domain: domain
                    .as_ref()
                    .map(|domain| Box::new(domain.remap_ids(def_of, local_of))),
            },
            Self::UInt { width } => Self::UInt {
                width: width.remap_ids(def_of, local_of),
            },
            Self::Bits { width } => Self::Bits {
                width: width.remap_ids(def_of, local_of),
            },
            Self::SInt { width } => Self::SInt {
                width: width.remap_ids(def_of, local_of),
            },
            Self::Array { len, elem } => Self::Array {
                len: len.remap_ids(def_of, local_of),
                elem: Box::new(elem.remap_ids(def_of, local_of)),
            },
            Self::View { base, view } => Self::View {
                base: Box::new(base.remap_ids(def_of, local_of)),
                view: view.clone(),
            },
            Self::Named {
                name,
                def,
                generic,
                kind,
                args,
            } => Self::Named {
                name: name.clone(),
                def: def.and_then(def_of),
                generic: generic.and_then(local_of),
                kind: *kind,
                args: args
                    .iter()
                    .map(|arg| arg.remap_ids(def_of, local_of))
                    .collect(),
            },
            Self::Unknown => Self::Unknown,
            Self::Nat => Self::Nat,
            Self::Bool => Self::Bool,
            Self::Bit => Self::Bit,
            Self::Domain => Self::Domain,
            Self::Str => Self::Str,
        }
    }

    pub fn label(&self) -> String {
        match self {
            Self::Unknown => "<unknown>".to_string(),
            Self::Nat => "nat".to_string(),
            Self::Bool => "bool".to_string(),
            Self::Bit => "Bit".to_string(),
            Self::Clock { domain: None } => "Clock".to_string(),
            Self::Clock {
                domain: Some(domain),
            } => format!("Clock<{}>", domain.label()),
            Self::Reset {
                domain,
                mode,
                polarity,
            } => reset::label(domain.as_deref(), *mode, *polarity),
            Self::Domain => "Domain".to_string(),
            Self::Str => "string".to_string(),
            Self::UInt { width } => format!("UInt<{width}>"),
            Self::Bits { width } => format!("Bits<{width}>"),
            Self::SInt { width } => format!("SInt<{width}>"),
            Self::Array { len, elem } => format!("[{}; {len}]", elem.label()),
            Self::View { base, view } => format!("{}.{view}", base.label()),
            Self::Named { name, args, .. } if args.is_empty() => name.clone(),
            Self::Named { name, args, .. } => {
                let args = args
                    .iter()
                    .map(TirGenericArg::label)
                    .collect::<Vec<_>>()
                    .join(", ");
                format!("{name}<{args}>")
            }
        }
    }

    pub fn definition(&self) -> Option<DefId> {
        match self {
            Self::Named { def, .. } => *def,
            Self::View { base, .. } => base.definition(),
            Self::Array { elem, .. } => elem.definition(),
            _ => None,
        }
    }

    pub fn generic_args(&self) -> &[TirGenericArg] {
        match self {
            Self::Named { args, .. } => args,
            Self::View { base, .. } => base.generic_args(),
            _ => &[],
        }
    }

    fn selected_view(&self) -> Option<&str> {
        match self {
            Self::View { view, .. } => Some(view.as_str()),
            Self::Array { elem, .. } => elem.selected_view(),
            _ => None,
        }
    }

    #[cfg(test)]
    pub fn definition_kind(&self) -> Option<HirDefKind> {
        match self {
            Self::Named { kind, .. } => *kind,
            Self::View { base, .. } => base.definition_kind(),
            Self::Array { elem, .. } => elem.definition_kind(),
            _ => None,
        }
    }

    pub(super) fn with_args(self, args: Vec<TirGenericArg>) -> Self {
        match self {
            Self::Named {
                name,
                def,
                generic,
                kind,
                ..
            } => Self::Named {
                name,
                def,
                generic,
                kind,
                args,
            },
            other => other,
        }
    }
}

#[cfg(test)]
impl TirDesign {
    pub fn binding_type_id(&self, binding: BindingRef) -> Option<TypeId> {
        self.binding_types().get(&binding).copied()
    }

    pub fn binding_type_generic_local(&self, binding: BindingRef) -> Option<LocalId> {
        let ty = self.binding_types().get(&binding)?;
        match self.type_table().get(*ty)? {
            TirType::Named { generic, .. } => *generic,
            _ => None,
        }
    }

    pub fn binding_uint_width_local(&self, binding: BindingRef) -> Option<LocalId> {
        let ty = self.binding_types().get(&binding)?;
        match self.type_table().get(*ty)? {
            TirType::UInt { width } => width.local(),
            _ => None,
        }
    }
}

impl TypePhaseChecker {
    pub(super) fn infer_expr_type(&self, owner: DefId, expr: &HirBodyExpr) -> TirType {
        match &expr.node {
            HirExprNode::Int(_) => TirType::Nat,
            HirExprNode::Bool(_) => TirType::Bool,
            HirExprNode::Str(_) => TirType::Str,
            HirExprNode::Ident(_) => self
                .hir
                .expr_resolution(owner, expr)
                .ok()
                .flatten()
                .and_then(|resolution| self.type_for_resolution(resolution))
                .unwrap_or(TirType::Unknown),
            HirExprNode::GenericApp { callee, .. } | HirExprNode::Group(callee) => {
                self.infer_expr_type(owner, callee)
            }
            HirExprNode::Field { base, field } => {
                self.infer_field_expr_type(expr, owner, base, field)
            }
            HirExprNode::Index { base, index } => {
                if let HirExprNode::Range { start, end } = &index.node
                    && let (Some(high), Some(low)) =
                        (self.nat_value(owner, start), self.nat_value(owner, end))
                    && let Some(width) = high.checked_sub(low).and_then(|n| n.checked_add(1))
                {
                    TirType::UInt {
                        width: TirConstTerm::NatLiteral(width),
                    }
                } else {
                    self.infer_index_type(owner, base)
                }
            }
            HirExprNode::Unary { op, expr } => match self.infer_expr_type(owner, expr) {
                TirType::Reset { .. } if *op == syl_syntax::UnaryOp::NotWord => TirType::Bit,
                ty => ty,
            },
            HirExprNode::Binary { op, left, right } if self.binary_returns_bool(*op) => {
                self.comparison_type(owner, expr, [left, right])
            }
            HirExprNode::Binary {
                op: BinaryOp::EqWord,
                ..
            } => TirType::Bit,
            HirExprNode::Binary { left, right, op } => match self.infer_expr_type(owner, left) {
                TirType::Nat
                    if compat::is_int_literal(left)
                        && !matches!(op, BinaryOp::Shl | BinaryOp::Shr | BinaryOp::AShr) =>
                {
                    self.infer_expr_type(owner, right)
                }
                ty => ty,
            },
            HirExprNode::Place { callee, .. } => self
                .callee_root(callee)
                .and_then(|root| self.hir.expr_resolution(owner, root).ok().flatten())
                .and_then(|resolution| match resolution {
                    HirResolution::Def(def) => {
                        super::return_type::ReturnTypeResolver::new(self, owner, def, callee)
                            .resolve()
                    }
                    _ => None,
                })
                .unwrap_or(TirType::Unknown),
            HirExprNode::Call { callee, args } => self.bit_call(owner, callee, args).map_or_else(
                || self.infer_call_type(owner, callee),
                |r| r.unwrap_or(TirType::Unknown),
            ),
            HirExprNode::Block(block) => block
                .tail
                .as_deref()
                .map(|tail| self.infer_expr_type(owner, tail))
                .unwrap_or(TirType::Unknown),
            HirExprNode::Aggregate { ty, .. } => self
                .type_from_mir_type_ref(owner, ty)
                .unwrap_or(TirType::Unknown),
            HirExprNode::Match { arms, .. } => {
                self.infer_branch_type(owner, arms.iter().map(|arm| &arm.value))
            }
            HirExprNode::Select { arms, .. } => {
                self.infer_branch_type(owner, arms.iter().map(|arm| &arm.value))
            }
            _ => TirType::Unknown,
        }
    }

    pub(super) fn type_from_mir_type_ref(
        &self,
        owner: DefId,
        ty: &MirTypeRef,
    ) -> Result<TirType, CompileError> {
        let result = self.decoded_type(owner, ty)?;
        self.check_dimensions(&result, ty.span())?;
        Ok(result)
    }

    // Defer layout checks on a field until its owner's arguments are bound.
    fn decoded_type(&self, owner: DefId, ty: &MirTypeRef) -> Result<TirType, CompileError> {
        let const_terms = TirConstTermResolver::new(self, owner);
        if let Some(path) = ty.path() {
            return match path.last().map(String::as_str) {
                Some("nat") => Ok(TirType::Nat),
                Some("bool") => Ok(TirType::Bool),
                Some("string" | "Str") => Ok(TirType::Str),
                Some("Bit") => Ok(TirType::Bit),
                Some("Clock") => Ok(TirType::Clock { domain: None }),
                Some("Reset") => self.parse_reset_type_ref(owner, ty),
                Some("Domain") => Ok(TirType::Domain),
                Some(name) => {
                    let named = self.named_type_from_mir_path(owner, ty, name)?;
                    self.check_type_arity(&named, named.generic_args().len(), ty.span())?;
                    Ok(named)
                }
                None => Ok(TirType::Unknown),
            };
        }
        if let Some(base) = ty.generic_base() {
            if base.type_name() == Some("Reset") {
                return self.parse_reset_type_ref(owner, ty);
            }
            if let Some(kind @ ("Clock" | "UInt" | "Bits" | "SInt")) = base.type_name() {
                let [arg] = ty.args().unwrap_or_default() else {
                    return Err(CompileError::lowering_at(
                        TirError::TypeMismatch {
                            expected: format!("one generic argument for {kind}"),
                            actual: ty.args().unwrap_or_default().len().to_string(),
                        },
                        ty.span(),
                    ));
                };
                if kind == "Clock" {
                    self.check_kind(owner, arg, "Domain")?;
                    return Ok(TirType::Clock {
                        domain: Some(Box::new(self.type_from_mir_type_ref(owner, arg)?)),
                    });
                }
                let width = self.width_term(owner, arg)?;
                self.check_kind(owner, arg, "nat")?;
                return Ok(match kind {
                    "UInt" => TirType::UInt { width },
                    "Bits" => TirType::Bits { width },
                    _ => TirType::SInt { width },
                });
            }
            let base_ty = if let Some(name) = base.path_name() {
                self.named_type_from_mir_path(owner, base, name)?
            } else {
                self.type_from_mir_type_ref(owner, base)?
            };
            self.check_type_arity(&base_ty, ty.args().unwrap_or_default().len(), ty.span())?;
            let args = self.generic_args_from_mir_type_refs(
                owner,
                &base_ty,
                ty.args().unwrap_or_default(),
            )?;
            return Ok(base_ty.with_args(args));
        }
        if let Some((len, elem)) = ty.array() {
            Self::check_dimension_expansion(ty)?;
            self.check_array_length(owner, len)?;
            return Ok(TirType::Array {
                len: const_terms.resolve_mir_const_expr(len),
                elem: Box::new(self.decoded_type(owner, elem)?),
            });
        }
        if let Some((base, view)) = ty.view_select() {
            let base_ty = self.decoded_type(owner, base)?;
            return Ok(TirType::View {
                base: Box::new(base_ty),
                view: view.to_string(),
            });
        }
        Ok(TirType::Unknown)
    }

    fn named_type_from_mir_path(
        &self,
        owner: DefId,
        ty: &MirTypeRef,
        name: &str,
    ) -> Result<TirType, CompileError> {
        if let Some(generic) = self.owner_generic_id(owner, name) {
            if let Some(ty) = self.specialized_types.get(&generic) {
                return Ok(ty.clone());
            }
            return Ok(TirType::Named {
                name: name.to_string(),
                def: None,
                generic: Some(generic),
                kind: None,
                args: Vec::new(),
            });
        }
        let Some(def) = self.hir.type_def_for_mir_type(owner, ty) else {
            return Err(CompileError::lowering_at(
                TirError::UnknownType {
                    name: name.to_string(),
                },
                ty.span(),
            ));
        };
        let kind = self.hir.def_kind(def);
        if !matches!(
            kind,
            Some(
                HirDefKind::Enum | HirDefKind::Struct | HirDefKind::Bundle | HirDefKind::Interface
            )
        ) {
            return Err(CompileError::lowering_at(
                TirError::UnknownType {
                    name: name.to_string(),
                },
                ty.span(),
            ));
        }
        Ok(TirType::Named {
            name: name.to_string(),
            def: Some(def),
            generic: None,
            kind,
            args: Vec::new(),
        })
    }

    fn generic_args_from_mir_type_refs(
        &self,
        owner: DefId,
        base: &TirType,
        args: &[MirTypeRef],
    ) -> Result<Vec<TirGenericArg>, CompileError> {
        let formals = base
            .definition()
            .map(|def| self.signature_generics(def))
            .unwrap_or_default();
        args.iter()
            .enumerate()
            .map(|(index, arg)| {
                let formal = formals.get(index).ok_or_else(|| {
                    CompileError::lowering_at(
                        TirError::TypeMismatch {
                            expected: format!("{} generic arguments", formals.len()),
                            actual: args.len().to_string(),
                        },
                        arg.span(),
                    )
                })?;
                if formal.kind.is_none()
                    && base
                        .definition()
                        .is_some_and(|def| self.hir.structs().contains_key(&def))
                {
                    return self
                        .type_from_mir_type_ref(owner, arg)
                        .map(Box::new)
                        .map(TirGenericArg::Type);
                }
                self.checked_generic_arg(owner, formal, arg)
            })
            .collect()
    }

    fn infer_field_expr_type(
        &self,
        expr: &HirBodyExpr,
        owner: DefId,
        base: &HirBodyExpr,
        field: &str,
    ) -> TirType {
        if let Some((enum_def, _)) = self.hir.enum_variant_expr(expr) {
            return self.named_type_for_def(enum_def);
        }
        self.infer_field_type(owner, base, field)
    }

    fn infer_field_type(&self, owner: DefId, base: &HirBodyExpr, field: &str) -> TirType {
        let base_ty = self.infer_expr_type(owner, base);
        self.field_type_for(&base_ty, field)
            .unwrap_or(TirType::Unknown)
    }

    fn named_type_for_def(&self, def: DefId) -> TirType {
        TirType::Named {
            name: self.hir.def_name(def).unwrap_or("<unknown>").to_string(),
            def: Some(def),
            generic: None,
            kind: self.hir.def_kind(def),
            args: Vec::new(),
        }
    }

    fn infer_index_type(&self, owner: DefId, base: &HirBodyExpr) -> TirType {
        match self.infer_expr_type(owner, base) {
            TirType::Array { elem, .. } => *elem,
            TirType::UInt { .. } | TirType::Bits { .. } | TirType::SInt { .. } | TirType::Bit => {
                TirType::Bit
            }
            _ => TirType::Unknown,
        }
    }

    fn infer_call_type(&self, owner: DefId, callee: &HirBodyExpr) -> TirType {
        if matches!(&callee.node,HirExprNode::Ident(name) if name=="clog2")
            && self
                .hir
                .expr_resolution(owner, callee)
                .ok()
                .flatten()
                .is_none()
        {
            return TirType::Nat;
        }
        if let HirExprNode::GenericApp { args, .. } = &callee.node
            && matches!(
                super::BuiltinResolver::new(&self.hir, Some(owner)).resolve_call_callee(callee),
                Some(super::BuiltinIntrinsic::HighZ | super::BuiltinIntrinsic::Zero)
            )
            && let [ty] = args.as_slice()
        {
            return self
                .type_from_mir_type_ref(owner, ty)
                .unwrap_or(TirType::Unknown);
        }
        let extension = self.extension_method_call(owner, callee);
        if let Some(call) = &extension
            && let Some(item) = self.hir.fns().get(&call.method)
        {
            return item
                .ret_ty
                .as_ref()
                .and_then(|ret| self.type_from_mir_type_ref(call.method, &ret.ty).ok())
                .unwrap_or(TirType::Unknown);
        }
        let Some(map_def) = self.map_callee_def(owner, callee).or_else(|| {
            extension
                .filter(|call| self.hir.def_kind(call.method) == Some(HirDefKind::Map))
                .map(|call| call.method)
        }) else {
            return self.infer_expr_type(owner, callee);
        };
        super::return_type::ReturnTypeResolver::new(self, owner, map_def, callee)
            .resolve()
            .unwrap_or(TirType::Unknown)
    }

    fn type_for_resolution(&self, resolution: HirResolution) -> Option<TirType> {
        match resolution {
            HirResolution::Local(id) => self
                .binding_types
                .get(&BindingRef::Local(id))
                .and_then(|id| self.type_table.get(*id))
                .cloned(),
            HirResolution::Def(id) => {
                self.declared_def_type(id, &mut std::collections::BTreeSet::new())
            }
            _ => None,
        }
    }

    fn mir_type_label(&self, owner: DefId, ty: &MirTypeRef) -> String {
        self.type_from_mir_type_ref(owner, ty)
            .map_or_else(|_| "<unknown>".to_string(), |ty| ty.label())
    }

    fn binary_returns_bool(&self, op: BinaryOp) -> bool {
        matches!(
            op,
            BinaryOp::EqEq
                | BinaryOp::NotEq
                | BinaryOp::Lt
                | BinaryOp::LtEq
                | BinaryOp::Gt
                | BinaryOp::GtEq
                | BinaryOp::AndAnd
                | BinaryOp::OrOr
        )
    }
}
