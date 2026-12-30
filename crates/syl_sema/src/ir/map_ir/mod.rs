use crate::{
    CompileError, EirError, TirError,
    hir::resolve::HirResolution,
    hir::{
        HirBodyExpr, HirCallArg, HirDefKind, HirDesign, HirExprNode, HirMapItem, HirMatchArm,
        HirNamedExpr, HirSelectArm, view::HirDesignViewExt,
    },
    ir::mir::MirPattern,
    tir::{BuiltinIntrinsic, BuiltinResolver, TirDesign, TirGenericArg, TirType},
};
use std::collections::BTreeMap;
use syl_hir::{DefId, LocalId};

mod metrics;
mod types;

pub use types::{
    MapBinaryOp, MapConstExpr, MapGenericArg, MapPattern, MapSelectMode, MapTypeRef, MapUnaryOp,
};

pub(crate) trait MapLoweringContext {
    fn nat_value(&self, _owner: DefId, _expr: &HirBodyExpr) -> Option<u64> {
        None
    }

    fn hir(&self) -> &HirDesign;

    fn expr_resolution(
        &self,
        owner: DefId,
        expr: &HirBodyExpr,
    ) -> Result<Option<HirResolution>, CompileError>;

    fn expr_type(&self, owner: DefId, expr: &HirBodyExpr) -> Option<&TirType>;

    fn builtin_intrinsic(&self, owner: DefId, callee: &HirBodyExpr) -> Option<BuiltinIntrinsic>;

    fn extension_method_call<'a>(
        &self,
        owner: DefId,
        callee: &'a HirBodyExpr,
    ) -> Option<(DefId, &'a HirBodyExpr, Vec<TirGenericArg>)>;

    fn enum_variant_value(&self, expr: &HirBodyExpr) -> Option<u64>;

    fn def_kind(&self, def: DefId) -> Option<HirDefKind>;

    fn def_name(&self, def: DefId) -> Option<&str>;
}
#[cfg(test)]
mod tests;

impl MapLoweringContext for TirDesign {
    fn nat_value(&self, owner: DefId, expr: &HirBodyExpr) -> Option<u64> {
        self.constant_nat(owner, expr)
    }

    fn hir(&self) -> &HirDesign {
        TirDesign::hir(self)
    }

    fn expr_resolution(
        &self,
        owner: DefId,
        expr: &HirBodyExpr,
    ) -> Result<Option<HirResolution>, CompileError> {
        TirDesign::hir(self).expr_resolution(owner, expr)
    }

    fn expr_type(&self, owner: DefId, expr: &HirBodyExpr) -> Option<&TirType> {
        let id = match &expr.node {
            HirExprNode::Ident(_) => TirDesign::hir(self)
                .expr_resolution(owner, expr)
                .ok()
                .flatten()
                .and_then(|resolution| match resolution {
                    HirResolution::Local(id) => self
                        .binding_types()
                        .get(&crate::tir::BindingRef::Local(id))
                        .copied(),
                    HirResolution::Def(id) => self
                        .binding_types()
                        .get(&crate::tir::BindingRef::Def(id))
                        .copied(),
                    _ => None,
                })?,
            _ => *self.expr_types().get(&expr.id())?,
        };
        self.type_table().get(id)
    }

    fn builtin_intrinsic(&self, owner: DefId, callee: &HirBodyExpr) -> Option<BuiltinIntrinsic> {
        BuiltinResolver::new(TirDesign::hir(self), Some(owner)).resolve_call_callee(callee)
    }

    fn extension_method_call<'a>(
        &self,
        owner: DefId,
        callee: &'a HirBodyExpr,
    ) -> Option<(DefId, &'a HirBodyExpr, Vec<TirGenericArg>)> {
        TirDesign::extension_method_call(self, owner, callee)
            .map(|call| (call.method, call.receiver, call.inferred_args))
    }

    fn enum_variant_value(&self, expr: &HirBodyExpr) -> Option<u64> {
        let (enum_def, variant) = TirDesign::hir(self).enum_variant_expr(expr)?;
        self.enum_variant_values()
            .get(&crate::hir::HirEnumVariantKey::new(enum_def, variant))
            .copied()
    }

    fn def_kind(&self, def: DefId) -> Option<HirDefKind> {
        TirDesign::hir(self).def_kind(def)
    }

    fn def_name(&self, def: DefId) -> Option<&str> {
        TirDesign::hir(self).def_name(def)
    }
}

#[non_exhaustive]
pub struct MapIrProgram {
    maps: BTreeMap<DefId, MapFunction>,
}

impl MapIrProgram {
    fn new(maps: BTreeMap<DefId, MapFunction>) -> Self {
        Self { maps }
    }

    pub fn get(&self, id: DefId) -> Option<&MapFunction> {
        self.maps.get(&id)
    }

    pub fn len(&self) -> usize {
        self.maps.len()
    }

    pub fn is_empty(&self) -> bool {
        self.maps.is_empty()
    }
}

#[non_exhaustive]
pub struct MapFunction {
    generics: Vec<String>,
    params: Vec<MapParam>,
    body: MapExpr,
}

impl MapFunction {
    fn new(generics: Vec<String>, params: Vec<MapParam>, body: MapExpr) -> Self {
        Self {
            generics,
            params,
            body,
        }
    }

    pub fn generics(&self) -> &[String] {
        &self.generics
    }

    pub fn params(&self) -> &[MapParam] {
        &self.params
    }

    pub fn body(&self) -> &MapExpr {
        &self.body
    }
}

#[non_exhaustive]
pub struct MapParam {
    id: Option<LocalId>,
    name: String,
    ty: MapTypeRef,
}

impl MapParam {
    fn new(id: Option<LocalId>, name: String, ty: MapTypeRef) -> Self {
        Self { id, name, ty }
    }

    pub fn id(&self) -> Option<LocalId> {
        self.id
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn ty(&self) -> &MapTypeRef {
        &self.ty
    }
}

#[non_exhaustive]
pub struct MapLocalRef {
    id: Option<LocalId>,
    name: String,
}

impl MapLocalRef {
    fn new(id: Option<LocalId>, name: String) -> Self {
        Self { id, name }
    }

    pub fn id(&self) -> Option<LocalId> {
        self.id
    }

    pub fn name(&self) -> &str {
        &self.name
    }
}

#[non_exhaustive]
pub enum MapExpr {
    /// A single base followed by disjoint, named bundle projections.
    Update {
        args: Vec<MapArg>,
        span: syl_span::Span,
    },
    Ident(MapLocalRef),
    Int(u128),
    Bool(bool),
    Str(String),
    Unary {
        op: MapUnaryOp,
        expr: Box<MapExpr>,
    },
    Binary {
        op: MapBinaryOp,
        left: Box<MapExpr>,
        right: Box<MapExpr>,
    },
    BuiltinHighZ,
    BuiltinZero,
    BitCall {
        name: String,
        generic_args: Vec<MapGenericArg>,
        args: Vec<MapArg>,
    },
    Call {
        callee: DefId,
        generic_args: Vec<MapGenericArg>,
        args: Vec<MapArg>,
    },
    Aggregate {
        ty: MapTypeRef,
        fields: Vec<MapNamedExpr>,
    },
    Field {
        base: Box<MapExpr>,
        field: String,
    },
    Index {
        base: Box<MapExpr>,
        index: Box<MapExpr>,
    },
    Match {
        value: Box<MapExpr>,
        arms: Vec<MapMatchArm>,
    },
    Select {
        mode: MapSelectMode,
        arms: Vec<MapSelectArm>,
    },
}

#[non_exhaustive]
pub struct MapArg {
    name: Option<String>,
    value: MapExpr,
}

impl MapArg {
    fn new(name: Option<String>, value: MapExpr) -> Self {
        Self { name, value }
    }

    pub fn name(&self) -> Option<&str> {
        self.name.as_deref()
    }

    pub fn value(&self) -> &MapExpr {
        &self.value
    }
}

#[non_exhaustive]
pub struct MapNamedExpr {
    name: String,
    value: MapExpr,
}

impl MapNamedExpr {
    fn new(name: String, value: MapExpr) -> Self {
        Self { name, value }
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn value(&self) -> &MapExpr {
        &self.value
    }
}

#[non_exhaustive]
pub struct MapMatchArm {
    pattern: MapPattern,
    value: MapExpr,
}

impl MapMatchArm {
    fn new(pattern: MapPattern, value: MapExpr) -> Self {
        Self { pattern, value }
    }

    pub fn pattern(&self) -> &MapPattern {
        &self.pattern
    }

    pub fn value(&self) -> &MapExpr {
        &self.value
    }
}

#[non_exhaustive]
pub struct MapSelectArm {
    pattern: MapExpr,
    value: MapExpr,
}

impl MapSelectArm {
    fn new(pattern: MapExpr, value: MapExpr) -> Self {
        Self { pattern, value }
    }

    pub fn pattern(&self) -> &MapExpr {
        &self.pattern
    }

    pub fn value(&self) -> &MapExpr {
        &self.value
    }
}

#[non_exhaustive]
pub struct MapIrBuilder<'a> {
    ctx: &'a dyn MapLoweringContext,
}

impl<'a> MapIrBuilder<'a> {
    pub fn new(tir: &'a TirDesign) -> Self {
        Self { ctx: tir }
    }

    #[cfg(test)]
    pub(crate) fn with_context(ctx: &'a dyn MapLoweringContext) -> Self {
        Self { ctx }
    }

    pub fn build(&self) -> Result<MapIrProgram, CompileError> {
        let mut maps = BTreeMap::new();
        for (owner, map) in self.ctx.hir().maps() {
            maps.insert(*owner, self.lower_map(*owner, map)?);
        }
        Ok(MapIrProgram::new(maps))
    }

    fn lower_map(&self, owner: DefId, map: &HirMapItem) -> Result<MapFunction, CompileError> {
        let generics = map
            .generics
            .iter()
            .map(|generic| generic.name.clone())
            .collect();
        let params = map
            .params
            .iter()
            .map(|param| MapParam::new(param.id, param.name.clone(), MapTypeRef::from(&param.ty)))
            .collect();
        Ok(MapFunction::new(
            generics,
            params,
            self.lower_expr(owner, &map.body)?,
        ))
    }

    fn lower_expr(&self, owner: DefId, expr: &HirBodyExpr) -> Result<MapExpr, CompileError> {
        let lowered = match &expr.node {
            HirExprNode::Ident(name) => MapExpr::Ident(self.local_ref_for_expr(owner, expr, name)),
            HirExprNode::Int(value) => MapExpr::Int(*value),
            HirExprNode::Bool(value) => MapExpr::Bool(*value),
            HirExprNode::Str(value) => MapExpr::Str(value.clone()),
            HirExprNode::Unary { op, expr } => {
                let op = MapUnaryOp::from(*op);
                if matches!(op, MapUnaryOp::Unsupported) {
                    return Err(CompileError::lowering_at(
                        TirError::InvalidElaborationExpression,
                        expr.span(),
                    ));
                }
                MapExpr::Unary {
                    op,
                    expr: Box::new(self.lower_expr(owner, expr)?),
                }
            }
            HirExprNode::Binary {
                op, left, right, ..
            } => {
                let op = MapBinaryOp::from(*op);
                if matches!(op, MapBinaryOp::Unsupported) {
                    return Err(CompileError::lowering_at(
                        TirError::InvalidElaborationExpression,
                        expr.span(),
                    ));
                }
                MapExpr::Binary {
                    op,
                    left: Box::new(self.lower_expr(owner, left)?),
                    right: Box::new(self.lower_expr(owner, right)?),
                }
            }
            HirExprNode::Call { callee, args } => return self.lower_call(owner, callee, args),
            HirExprNode::GenericApp { callee, .. } | HirExprNode::Group(callee) => {
                return self.lower_expr(owner, callee);
            }
            HirExprNode::Aggregate { ty, fields } => MapExpr::Aggregate {
                ty: MapTypeRef::from(ty.as_ref()),
                fields: self.lower_named_exprs(owner, fields)?,
            },
            HirExprNode::Field { base, field } => {
                if let Some(value) = self.ctx.enum_variant_value(expr) {
                    MapExpr::Int(value.into())
                } else {
                    MapExpr::Field {
                        base: Box::new(self.lower_expr(owner, base)?),
                        field: field.clone(),
                    }
                }
            }
            HirExprNode::Index { base, index }
                if matches!(&index.node, HirExprNode::Range { .. }) =>
            {
                let HirExprNode::Range { start, end } = &index.node else {
                    unreachable!()
                };
                let bounds = self
                    .ctx
                    .nat_value(owner, start)
                    .zip(self.ctx.nat_value(owner, end));
                let Some((high, low)) = bounds.filter(|(h, l)| h >= l && *h < u64::from(u32::MAX))
                else {
                    return Err(CompileError::lowering_at(
                        TirError::InvalidElaborationExpression,
                        index.span(),
                    ));
                };
                MapExpr::BitCall {
                    name: "$part_select".into(),
                    generic_args: vec![],
                    args: vec![
                        MapArg::new(None, self.lower_expr(owner, base)?),
                        MapArg::new(None, MapExpr::Int(low.into())),
                        MapArg::new(None, MapExpr::Int((high - low + 1).into())),
                    ],
                }
            }
            HirExprNode::Index { base, index } => MapExpr::Index {
                base: Box::new(self.lower_expr(owner, base)?),
                index: Box::new(self.lower_expr(owner, index)?),
            },
            HirExprNode::Match { expr, arms } => MapExpr::Match {
                value: Box::new(self.lower_expr(owner, expr)?),
                arms: self.lower_match_arms(owner, expr, arms)?,
            },
            HirExprNode::Select { mode, arms } => MapExpr::Select {
                mode: MapSelectMode::from(*mode),
                arms: self.lower_select_arms(owner, arms)?,
            },
            HirExprNode::Block(_)
            | HirExprNode::Place { .. }
            | HirExprNode::For { .. }
            | HirExprNode::CompileError { .. }
            | HirExprNode::Range { .. }
            | HirExprNode::Unsupported => {
                return Err(CompileError::lowering_at(
                    TirError::InvalidElaborationExpression,
                    expr.span(),
                ));
            }
            _ => {
                return Err(CompileError::lowering_at(
                    TirError::InvalidElaborationExpression,
                    expr.span(),
                ));
            }
        };
        if matches!(&lowered, MapExpr::Field { .. } | MapExpr::Index { .. })
            && matches!(self.ctx.expr_type(owner, expr), Some(TirType::SInt { .. }))
        {
            return Ok(MapExpr::BitCall {
                name: "as_sint".into(),
                generic_args: vec![],
                args: vec![MapArg::new(None, lowered)],
            });
        }
        Ok(lowered)
    }

    fn lower_call(
        &self,
        owner: DefId,
        callee: &HirBodyExpr,
        args: &[HirCallArg],
    ) -> Result<MapExpr, CompileError> {
        if let Some((method, receiver, inferred_args)) =
            self.ctx.extension_method_call(owner, callee)
        {
            let mut lowered_args = vec![MapArg::new(None, self.lower_expr(owner, receiver)?)];
            lowered_args.extend(
                args.iter()
                    .map(|arg| {
                        Ok(MapArg::new(
                            arg.name.clone(),
                            self.lower_expr(owner, &arg.value)?,
                        ))
                    })
                    .collect::<Result<Vec<_>, CompileError>>()?,
            );
            let mut generic_args = self.generic_args(callee);
            if generic_args.is_empty() {
                generic_args = inferred_args.iter().map(MapGenericArg::from).collect();
            }
            return Ok(MapExpr::Call {
                callee: method,
                generic_args,
                args: lowered_args,
            });
        }
        let generic_args = self.generic_args(callee);
        match self.ctx.builtin_intrinsic(owner, callee) {
            Some(builtin @ (BuiltinIntrinsic::HighZ | BuiltinIntrinsic::Zero))
                if !generic_args.is_empty() =>
            {
                // Keep an explicit fill type available to a later packed
                // projection, even if the map has no assignment context.
                return Ok(MapExpr::BitCall {
                    name: if builtin == BuiltinIntrinsic::HighZ {
                        "z"
                    } else {
                        "zero"
                    }
                    .into(),
                    generic_args,
                    args: vec![],
                });
            }
            Some(BuiltinIntrinsic::Update) => {
                let args = args
                    .iter()
                    .map(|arg| {
                        Ok(MapArg::new(
                            arg.name.clone(),
                            self.lower_expr(owner, &arg.value)?,
                        ))
                    })
                    .collect::<Result<Vec<_>, CompileError>>()?;
                return Ok(MapExpr::Update {
                    args,
                    span: callee.span(),
                });
            }
            Some(BuiltinIntrinsic::HighZ) => return Ok(MapExpr::BuiltinHighZ),
            Some(BuiltinIntrinsic::Zero) => return Ok(MapExpr::BuiltinZero),
            _ => {}
        }
        let Some(callee_name) = self.expr_name(callee) else {
            return Err(CompileError::lowering_at(
                TirError::InvalidElaborationExpression,
                callee.span(),
            ));
        };
        let lowered_args = args
            .iter()
            .map(|arg| {
                Ok(MapArg::new(
                    arg.name.clone(),
                    self.lower_expr(owner, &arg.value)?,
                ))
            })
            .collect::<Result<Vec<_>, CompileError>>()?;
        let Some(root) = self.callee_root(callee) else {
            return Err(CompileError::lowering_at(
                TirError::InvalidElaborationExpression,
                callee.span(),
            ));
        };
        let Ok(Some(HirResolution::Def(def))) = self.ctx.expr_resolution(owner, root) else {
            if syl_hir::math::is_bit_builtin(&callee_name)
                || syl_hir::math::NatBuiltin::resolve(&callee_name).is_some()
            {
                return Ok(MapExpr::BitCall {
                    name: callee_name,
                    generic_args,
                    args: lowered_args,
                });
            }
            return Err(CompileError::lowering_at(
                EirError::UnknownHardwareValueCall { name: callee_name },
                callee.span(),
            ));
        };
        if self.ctx.def_kind(def) == Some(crate::hir::HirDefKind::Map) {
            Ok(MapExpr::Call {
                callee: def,
                generic_args,
                args: lowered_args,
            })
        } else {
            Err(CompileError::lowering_at(
                EirError::UnknownHardwareValueCall { name: callee_name },
                callee.span(),
            ))
        }
    }

    fn lower_named_exprs(
        &self,
        owner: DefId,
        fields: &[HirNamedExpr],
    ) -> Result<Vec<MapNamedExpr>, CompileError> {
        fields
            .iter()
            .map(|field| {
                Ok(MapNamedExpr::new(
                    field.name.clone(),
                    self.lower_expr(owner, &field.value)?,
                ))
            })
            .collect()
    }

    fn lower_match_arms(
        &self,
        owner: DefId,
        value: &HirBodyExpr,
        arms: &[HirMatchArm],
    ) -> Result<Vec<MapMatchArm>, CompileError> {
        let target_enum_name = self.match_target_enum_name(owner, value);
        arms.iter()
            .map(|arm| {
                Ok(MapMatchArm::new(
                    self.lower_match_pattern(&arm.pattern, target_enum_name.as_deref()),
                    self.lower_expr(owner, &arm.value)?,
                ))
            })
            .collect()
    }

    fn lower_match_pattern(
        &self,
        pattern: &MirPattern,
        target_enum_name: Option<&str>,
    ) -> MapPattern {
        match pattern {
            MirPattern::Path(path, _) if path.len() == 1 => {
                let Some(enum_name) = target_enum_name else {
                    return MapPattern::Path(path.clone());
                };
                MapPattern::Path(vec![enum_name.to_string(), path[0].clone()])
            }
            _ => MapPattern::from(pattern),
        }
    }

    fn match_target_enum_name(&self, owner: DefId, value: &HirBodyExpr) -> Option<String> {
        let ty = self.ctx.expr_type(owner, value)?;
        let def = ty.definition()?;
        (self.ctx.def_kind(def) == Some(crate::hir::HirDefKind::Enum))
            .then(|| self.ctx.def_name(def).map(str::to_string))
            .flatten()
    }

    fn lower_select_arms(
        &self,
        owner: DefId,
        arms: &[HirSelectArm],
    ) -> Result<Vec<MapSelectArm>, CompileError> {
        arms.iter()
            .map(|arm| {
                Ok(MapSelectArm::new(
                    self.lower_expr(owner, &arm.pattern)?,
                    self.lower_expr(owner, &arm.value)?,
                ))
            })
            .collect()
    }

    fn callee_root<'b>(&self, expr: &'b HirBodyExpr) -> Option<&'b HirBodyExpr> {
        let mut current = expr;
        loop {
            match &current.node {
                HirExprNode::Ident(_) => return Some(current),
                HirExprNode::GenericApp { callee, .. } | HirExprNode::Group(callee) => {
                    current = callee;
                }
                _ => return None,
            }
        }
    }

    fn expr_name(&self, expr: &HirBodyExpr) -> Option<String> {
        let mut current = expr;
        loop {
            match &current.node {
                HirExprNode::Ident(name) => return Some(name.clone()),
                HirExprNode::GenericApp { callee, .. } | HirExprNode::Group(callee) => {
                    current = callee;
                }
                _ => return None,
            }
        }
    }

    fn generic_args(&self, expr: &HirBodyExpr) -> Vec<MapGenericArg> {
        let mut current = expr;
        loop {
            match &current.node {
                HirExprNode::GenericApp { args, .. } => {
                    return args.iter().map(MapGenericArg::from).collect();
                }
                HirExprNode::Group(expr) => current = expr,
                _ => return Vec::new(),
            }
        }
    }

    fn local_ref_for_expr(&self, owner: DefId, expr: &HirBodyExpr, name: &str) -> MapLocalRef {
        let id = self
            .ctx
            .expr_resolution(owner, expr)
            .ok()
            .flatten()
            .and_then(|resolution| match resolution {
                HirResolution::Local(id) => Some(id),
                HirResolution::Def(_) => None,
                _ => None,
            });
        MapLocalRef::new(id, name.to_string())
    }
}
