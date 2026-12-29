use crate::eir::{EirBinaryOp, EirBound, EirExpr, EirGuard, EirPlace, EirUnaryOp};
use std::collections::{BTreeMap, BTreeSet};
use syl_hw::ObjectId;

mod bounds;
mod conditions;
mod overlap;

pub(crate) use bounds::layout::{DriverField, DriverLayout, LayoutKind};
pub(crate) use bounds::{DriverBitRange, DriverBound, DriverStaticRange};
pub(crate) use conditions::{LoopEndpoint, StaticTest, expression_inputs};

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[non_exhaustive]
pub(crate) enum DriverPlace {
    Object(DriverObject),
    Slice {
        base: Box<DriverPlace>,
        range: DriverBitRange,
    },
    IndexedPartSelect {
        base: Box<DriverPlace>,
        index: DriverExpr,
        width: DriverBound,
    },
    Index {
        base: Box<DriverPlace>,
        index: DriverExpr,
    },
    Expr(DriverExpr),
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[non_exhaustive]
pub(crate) struct DriverObject {
    id: ObjectId,
    name: String,
}

impl DriverObject {
    fn new(id: ObjectId, name: impl Into<String>) -> Self {
        Self {
            id,
            name: name.into(),
        }
    }

    pub(crate) fn id(&self) -> ObjectId {
        self.id
    }

    pub(crate) fn name(&self) -> &str {
        &self.name
    }
}

#[non_exhaustive]
struct ObjectMetadata {
    module: String,
    width: DriverBound,
    // Iterations that enclose the declaration create distinct objects.
    declaration_depth: usize,
}

#[non_exhaustive]
pub(crate) struct DriverObjectTable {
    objects: BTreeMap<(String, String), Vec<(EirGuard, ObjectId)>>,
    metadata: Vec<ObjectMetadata>,
    memories: BTreeSet<ObjectId>,
    parameters: BTreeSet<(String, String)>,
    layouts: BTreeMap<ObjectId, (String, DriverLayout)>,
    choices: BTreeMap<String, conditions::StaticChoices>,
    symbolic_arrays: BTreeMap<ObjectId, (DriverBound, DriverBound)>,
}

impl DriverObjectTable {
    pub(crate) fn new() -> Self {
        Self {
            objects: BTreeMap::new(),
            metadata: Vec::new(),
            memories: BTreeSet::new(),
            parameters: BTreeSet::new(),
            layouts: BTreeMap::new(),
            choices: BTreeMap::new(),
            symbolic_arrays: BTreeMap::new(),
        }
    }

    pub(crate) fn intern_with_bound(
        &mut self,
        module: &str,
        name: &str,
        width: &EirBound,
        scope: &EirGuard,
    ) -> ObjectId {
        let declarations = self
            .objects
            .entry((module.to_string(), name.to_string()))
            .or_default();
        if let Some((_, id)) = declarations.iter().find(|(guard, _)| guard == scope) {
            return *id;
        }
        let id = ObjectId::new(self.metadata.len());
        // Preserve the separate length and stride for e.g. [N+1] UInt<W>.
        // A comparison in elements avoids expanding (N+1)*W into a sum.
        if let EirExpr::Binary {
            op: EirBinaryOp::Mul,
            left,
            right,
        } = width.expr()
            && !matches!(right.as_ref(), EirExpr::Int(_))
        {
            let stride = DriverBound::from_eir_expr(right);
            if stride.value().is_none() {
                self.symbolic_arrays
                    .insert(id, (DriverBound::from_eir_expr(left), stride));
            }
        }
        self.metadata.push(ObjectMetadata {
            module: module.to_owned(),
            width: DriverBound::from_eir_bound(width),
            declaration_depth: scope.frames().len(),
        });
        declarations.push((scope.clone(), id));
        id
    }

    pub(crate) fn record_layout(
        &mut self,
        id: ObjectId,
        name: &str,
        origin: &crate::eir::EirOrigin,
    ) {
        if let Some(layout) = origin.layout.as_deref()
            && let Some(width) = self.width(id)
            && let Some(layout) = DriverLayout::new(layout, width)
        {
            self.layouts.insert(id, (name.to_owned(), layout));
        }
    }

    pub(crate) fn layout(&self, id: ObjectId) -> Option<(&str, &DriverLayout)> {
        let (name, layout) = self.layouts.get(&id)?;
        Some((name, layout))
    }

    pub(crate) fn width(&self, id: ObjectId) -> Option<&DriverBound> {
        self.metadata.get(id.get()).map(|object| &object.width)
    }

    pub(crate) fn declaration_depth(&self, id: ObjectId) -> Option<usize> {
        self.metadata
            .get(id.get())
            .map(|object| object.declaration_depth)
    }

    pub(crate) fn array_length(
        &self,
        root: ObjectId,
        stride: &DriverBound,
    ) -> Option<&DriverBound> {
        let (length, width) = self.symbolic_arrays.get(&root)?;
        width.has_same_formula(stride).then_some(length)
    }

    pub(crate) fn mark_parameter(&mut self, module: &str, name: &str) {
        self.parameters.insert((module.to_owned(), name.to_owned()));
    }

    pub(crate) fn is_parameter(&self, root: ObjectId, name: &str, scope: &EirGuard) -> bool {
        self.metadata.get(root.get()).is_some_and(|object| {
            self.parameters
                .contains(&(object.module.clone(), name.to_owned()))
                && self.sibling_id(root, name, scope).is_none()
        })
    }

    pub(crate) fn mark_memory(&mut self, id: ObjectId) {
        self.memories.insert(id);
    }

    pub(in crate::driver) fn sibling_id(
        &self,
        root: ObjectId,
        name: &str,
        scope: &EirGuard,
    ) -> Option<ObjectId> {
        // The index can be declared below the array being indexed.
        let object = self.metadata.get(root.get())?;
        self.object_id(&object.module, name, scope)
    }

    pub(crate) fn sibling_width(
        &self,
        root: ObjectId,
        name: &str,
        scope: &EirGuard,
    ) -> Option<u64> {
        self.width(self.sibling_id(root, name, scope)?)?.value()
    }

    pub(crate) fn indexed_width(
        &self,
        root: ObjectId,
        name: &str,
        scope: &EirGuard,
    ) -> Option<u64> {
        let id = self.sibling_id(root, name, scope)?;
        if self.memories.contains(&id) {
            self.width(id)?.value()
        } else {
            Some(1)
        }
    }

    pub(crate) fn object_id(&self, module: &str, name: &str, scope: &EirGuard) -> Option<ObjectId> {
        // Generate blocks may reuse physical names, including at different
        // widths. Resolve the closest enclosing declaration for each access.
        self.objects
            .get(&(module.to_string(), name.to_string()))?
            .iter()
            .filter(|(guard, _)| scope.frames().starts_with(guard.frames()))
            .max_by_key(|(guard, _)| guard.frames().len())
            .map(|(_, id)| *id)
    }
}

#[non_exhaustive]
pub(crate) struct DriverPlaceResolver<'module, 'objects> {
    module: &'module str,
    scope: &'module EirGuard,
    objects: &'objects DriverObjectTable,
}

impl<'module, 'objects> DriverPlaceResolver<'module, 'objects> {
    pub(crate) fn new(
        module: &'module str,
        scope: &'module EirGuard,
        objects: &'objects DriverObjectTable,
    ) -> Self {
        Self {
            module,
            scope,
            objects,
        }
    }

    pub(crate) fn resolve_place(&self, place: &EirPlace) -> Result<DriverPlace, DriverPlaceError> {
        match place {
            EirPlace::Ident(name) => self.ident_place(name),
            EirPlace::Slice { base, high, low } => Ok(DriverPlace::Slice {
                base: Box::new(self.resolve_place(base)?),
                range: DriverBitRange::from_eir_bounds(low, high),
            }),
            EirPlace::IndexedPartSelect { base, index, width } => {
                Ok(DriverPlace::IndexedPartSelect {
                    base: Box::new(self.resolve_place(base)?),
                    index: DriverExpr::from_eir_expr(index)?,
                    width: DriverBound::from_eir_bound(width),
                })
            }
            EirPlace::Index { base, index } => Ok(DriverPlace::Index {
                base: Box::new(self.resolve_place(base)?),
                index: DriverExpr::from_eir_expr(index)?,
            }),
        }
    }

    fn ident_place(&self, name: &str) -> Result<DriverPlace, DriverPlaceError> {
        self.objects
            .object_id(self.module, name, self.scope)
            .map(|id| DriverPlace::Object(DriverObject::new(id, name)))
            .ok_or_else(|| DriverPlaceError::UnknownObject {
                module: self.module.to_string(),
                name: name.to_string(),
            })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[non_exhaustive]
pub(crate) enum DriverExpr {
    Ident(String),
    Int(u64),
    Bool(bool),
    Str(String),
    Zero,
    Unary {
        op: EirUnaryOp,
        expr: Box<DriverExpr>,
    },
    Binary {
        op: EirBinaryOp,
        left: Box<DriverExpr>,
        right: Box<DriverExpr>,
    },
    Mux {
        cond: Box<DriverExpr>,
        then_value: Box<DriverExpr>,
        else_value: Box<DriverExpr>,
    },
    Concat(Vec<DriverExpr>),
    Slice {
        value: Box<DriverExpr>,
        range: DriverBitRange,
    },
    IndexedPartSelect {
        value: Box<DriverExpr>,
        index: Box<DriverExpr>,
        width: DriverBound,
    },
    Index {
        value: Box<DriverExpr>,
        index: Box<DriverExpr>,
    },
    Call {
        name: String,
        args: Vec<DriverExpr>,
    },
}

impl DriverExpr {
    pub(crate) fn from_eir_expr(expr: &EirExpr) -> Result<Self, DriverExprError> {
        match expr {
            EirExpr::Ident(name) => Ok(Self::Ident(name.clone())),
            EirExpr::Int(value) => Ok(Self::Int(*value)),
            EirExpr::Bool(value) => Ok(Self::Bool(*value)),
            EirExpr::Str(value) => Ok(Self::Str(value.clone())),
            EirExpr::HighZ => Err(DriverExprError),
            EirExpr::Zero => Ok(Self::Zero),
            EirExpr::Unary { op, expr } => Ok(Self::Unary {
                op: *op,
                expr: Box::new(Self::from_eir_expr(expr)?),
            }),
            EirExpr::Binary { op, left, right } => Ok(Self::Binary {
                op: *op,
                left: Box::new(Self::from_eir_expr(left)?),
                right: Box::new(Self::from_eir_expr(right)?),
            }),
            EirExpr::Mux {
                cond,
                then_value,
                else_value,
            } => Ok(Self::Mux {
                cond: Box::new(Self::from_eir_expr(cond)?),
                then_value: Box::new(Self::from_eir_expr(then_value)?),
                else_value: Box::new(Self::from_eir_expr(else_value)?),
            }),
            EirExpr::Select { arms, default, .. } => {
                let mut expr = Self::from_eir_expr(default)?;
                for arm in arms.iter().rev() {
                    expr = Self::Mux {
                        cond: Box::new(Self::from_eir_expr(arm.guard())?),
                        then_value: Box::new(Self::from_eir_expr(arm.value())?),
                        else_value: Box::new(expr),
                    };
                }
                Ok(expr)
            }
            EirExpr::Concat(parts) => Ok(Self::Concat(
                parts
                    .iter()
                    .map(Self::from_eir_expr)
                    .collect::<Result<Vec<_>, DriverExprError>>()?,
            )),
            EirExpr::Slice { value, high, low } => Ok(Self::Slice {
                value: Box::new(Self::from_eir_expr(value)?),
                range: DriverBitRange::from_eir_bounds(low, high),
            }),
            EirExpr::IndexedPartSelect {
                value,
                index,
                width,
            } => Ok(Self::IndexedPartSelect {
                value: Box::new(Self::from_eir_expr(value)?),
                index: Box::new(Self::from_eir_expr(index)?),
                width: DriverBound::from_eir_bound(width),
            }),
            EirExpr::Index { value, index } => Ok(Self::Index {
                value: Box::new(Self::from_eir_expr(value)?),
                index: Box::new(Self::from_eir_expr(index)?),
            }),
            EirExpr::Call { name, args } => Ok(Self::Call {
                name: name.clone(),
                args: args
                    .iter()
                    .map(Self::from_eir_expr)
                    .collect::<Result<Vec<_>, DriverExprError>>()?,
            }),
            EirExpr::Unsupported { .. } => Err(DriverExprError),
        }
    }

    pub(crate) fn display(&self) -> String {
        match self {
            Self::Ident(name) => name.clone(),
            Self::Int(value) => value.to_string(),
            Self::Bool(value) => value.to_string(),
            Self::Str(value) => format!("str({value})"),
            Self::Zero => "zero".to_string(),
            Self::Unary { op, expr } => format!("{op:?}({})", expr.display()),
            Self::Binary { op, left, right } => {
                format!("{op:?}({},{})", left.display(), right.display())
            }
            Self::Mux {
                cond,
                then_value,
                else_value,
            } => format!(
                "mux({},{},{})",
                cond.display(),
                then_value.display(),
                else_value.display()
            ),
            Self::Concat(parts) => {
                let parts = parts
                    .iter()
                    .map(Self::display)
                    .collect::<Vec<_>>()
                    .join(",");
                format!("concat({parts})")
            }
            Self::Slice { value, range } => {
                format!("slice({},{})", value.display(), range.display())
            }
            Self::IndexedPartSelect {
                value,
                index,
                width,
            } => format!(
                "part({},{},{})",
                value.display(),
                index.display(),
                width.source()
            ),
            Self::Index { value, index } => {
                format!("idx({},{})", value.display(), index.display())
            }
            Self::Call { name, args } => {
                let args = args.iter().map(Self::display).collect::<Vec<_>>().join(",");
                format!("call({name},{args})")
            }
        }
    }

    fn references_root(&self, root: &str) -> bool {
        match self {
            Self::Ident(name) => name == root,
            Self::Unary { expr, .. } => expr.references_root(root),
            Self::Binary { left, right, .. } => {
                left.references_root(root) || right.references_root(root)
            }
            Self::Mux {
                cond,
                then_value,
                else_value,
            } => {
                cond.references_root(root)
                    || then_value.references_root(root)
                    || else_value.references_root(root)
            }
            Self::Concat(parts) => parts.iter().any(|expr| expr.references_root(root)),
            Self::Slice { value, .. } => value.references_root(root),
            Self::IndexedPartSelect { value, index, .. } | Self::Index { value, index } => {
                value.references_root(root) || index.references_root(root)
            }
            Self::Call { args, .. } => args.iter().any(|expr| expr.references_root(root)),
            Self::Int(_) | Self::Bool(_) | Self::Str(_) | Self::Zero => false,
        }
    }

    // Unrolling a generate loop substitutes its index but preserves the
    // enclosing additions. Collect at most one name and a checked offset.
    fn index_sum(&self, resolve: &impl Fn(&str) -> Option<u64>) -> Option<(Option<&str>, u64)> {
        match self {
            Self::Int(value) => Some((None, *value)),
            Self::Ident(name) => match resolve(name) {
                Some(value) => Some((None, value)),
                None => Some((Some(name), 0)),
            },
            Self::Binary {
                op: EirBinaryOp::Add,
                left,
                right,
            } => {
                let (a, x) = left.index_sum(resolve)?;
                let (b, y) = right.index_sum(resolve)?;
                if a.is_some() && b.is_some() {
                    return None;
                }
                Some((a.or(b), x.checked_add(y)?))
            }
            _ => None,
        }
    }

    pub(crate) fn constant_index(&self) -> Option<u64> {
        let (name, offset) = self.index_sum(&|_| None)?;
        name.is_none().then_some(offset)
    }

    // The caller must establish that the name is a static parameter or the
    // current generate index. Runtime arithmetic could wrap.
    pub(crate) fn index_with_offset(&self) -> Option<(&str, u64)> {
        let (name, offset) = self.index_sum(&|_| None)?;
        Some((name?, offset))
    }

    /// Resolve static parameters in a sum with exactly one occurrence of
    /// the induction variable. The loop shadows any outer binding of its name.
    pub(crate) fn static_index_offset(
        &self,
        index: &str,
        resolve: impl Fn(&str) -> Option<u64>,
    ) -> Option<u64> {
        let (name, offset) = self.index_sum(&|name| {
            if name == index { None } else { resolve(name) }
        })?;
        (name == Some(index)).then_some(offset)
    }

    pub(crate) fn as_int(&self) -> Option<u64> {
        match self {
            Self::Int(value) => Some(*value),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub(crate) struct DriverExprError;

#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub(crate) enum DriverPlaceError {
    UnsupportedExpr,
    UnknownObject { module: String, name: String },
}

impl From<DriverExprError> for DriverPlaceError {
    fn from(_: DriverExprError) -> Self {
        Self::UnsupportedExpr
    }
}

impl DriverPlace {
    pub(crate) fn display(&self) -> String {
        match self {
            Self::Object(object) => object.name().to_string(),
            Self::Slice { base, range } => {
                format!("slice({},{})", base.display(), range.display())
            }
            Self::IndexedPartSelect { base, index, width } => {
                format!(
                    "part({},{},{})",
                    base.display(),
                    index.display(),
                    width.source()
                )
            }
            Self::Index { base, index } => format!("idx({},{})", base.display(), index.display()),
            Self::Expr(expr) => expr.display(),
        }
    }

    pub(crate) fn overlaps(&self, other: &Self) -> bool {
        overlap::DriverPlaceOverlap::new(self, other).may_overlap()
    }

    #[cfg(test)]
    pub(crate) fn test_object(id: usize, name: &str) -> Self {
        Self::Object(DriverObject::new(ObjectId::new(id), name))
    }
}

#[cfg(test)]
mod tests;
