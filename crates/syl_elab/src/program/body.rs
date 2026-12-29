use crate::{
    mir::{MirBinaryOp, MirPattern, MirSelectMode, MirTypeRef, MirUnaryOp},
    source::{
        HirBlock, HirBodyExpr, HirCallArg, HirExprNode, HirMatchArm, HirNamedExpr, HirRegReset,
        HirSelectArm, HirStmt,
    },
};
use syl_hir::{ExprId, LocalId};
use syl_span::Span;

#[derive(Clone)]
#[non_exhaustive]
pub(crate) struct ElabBlock {
    pub(crate) stmts: Vec<ElabStmt>,
    pub(crate) tail: Option<Box<ElabExpr>>,
}

impl From<&HirBlock> for ElabBlock {
    fn from(value: &HirBlock) -> Self {
        Self {
            stmts: value.stmts.iter().map(ElabStmt::from).collect(),
            tail: value
                .tail
                .as_ref()
                .map(|expr| Box::new(ElabExpr::from(expr.as_ref()))),
        }
    }
}

#[derive(Clone)]
#[non_exhaustive]
pub(crate) enum ElabStmt {
    Error {
        span: Span,
    },
    Const {
        name: String,
        ty: Option<MirTypeRef>,
        value: ElabExpr,
        span: Span,
    },
    Let {
        name: String,
        ty: Option<MirTypeRef>,
        value: Option<ElabExpr>,
        span: Span,
    },
    Var {
        id: Option<LocalId>,
        name: String,
        ty: Option<MirTypeRef>,
        value: Option<ElabExpr>,
        span: Span,
    },
    Assign {
        target: ElabExpr,
        value: ElabExpr,
        span: Span,
    },
    Signal {
        attrs: Vec<syl_hir::HirAttribute>,
        name: String,
        ty: Option<MirTypeRef>,
        value: Option<ElabExpr>,
        span: Span,
    },
    Mem {
        attrs: Vec<syl_hir::HirAttribute>,
        init: Option<Vec<ElabExpr>>,
        name: String,
        ty: MirTypeRef,
        span: Span,
    },
    Reg {
        attrs: Vec<syl_hir::HirAttribute>,
        name: String,
        ty: Option<MirTypeRef>,
        reset: Option<ElabRegReset>,
        span: Span,
    },
    Drive {
        target: ElabExpr,
        value: ElabExpr,
        span: Span,
    },
    Next {
        name: String,
        value: ElabExpr,
        span: Span,
    },
    While {
        span: Span,
    },
    ElabIf {
        cond: ElabExpr,
        then_block: ElabBlock,
        else_block: Option<ElabBlock>,
        span: Span,
    },
    ElabFor {
        name: String,
        range: ElabExpr,
        body: ElabBlock,
        span: Span,
    },
    Expr(ElabExpr),
    Return(Span),
}

impl From<&HirStmt> for ElabStmt {
    fn from(value: &HirStmt) -> Self {
        match value {
            HirStmt::Error { span } => Self::Error { span: *span },
            HirStmt::Const {
                name,
                ty,
                value,
                span,
                ..
            } => Self::Const {
                name: name.clone(),
                ty: ty.clone(),
                value: ElabExpr::from(value),
                span: *span,
            },
            HirStmt::Let {
                name,
                ty,
                value,
                span,
                ..
            } => Self::Let {
                name: name.clone(),
                ty: ty.clone(),
                value: value.as_ref().map(ElabExpr::from),
                span: *span,
            },
            HirStmt::Var {
                id,
                name,
                ty,
                value,
                span,
            } => Self::Var {
                id: *id,
                name: name.clone(),
                ty: ty.clone(),
                value: value.as_ref().map(ElabExpr::from),
                span: *span,
            },
            HirStmt::Assign {
                target,
                value,
                span,
            } => Self::Assign {
                target: ElabExpr::from(target),
                value: ElabExpr::from(value),
                span: *span,
            },
            HirStmt::Signal {
                attrs,
                name,
                ty,
                value,
                span,
                ..
            } => Self::Signal {
                attrs: attrs.clone(),
                name: name.clone(),
                ty: ty.clone(),
                value: value.as_ref().map(ElabExpr::from),
                span: *span,
            },
            HirStmt::Mem {
                name,
                ty,
                span,
                attrs,
                init,
                ..
            } => Self::Mem {
                attrs: attrs.clone(),
                init: init
                    .as_ref()
                    .map(|v| v.iter().map(ElabExpr::from).collect()),
                name: name.clone(),
                ty: ty.clone(),
                span: *span,
            },
            HirStmt::Reg {
                attrs,
                name,
                ty,
                reset,
                span,
                ..
            } => Self::Reg {
                attrs: attrs.clone(),
                name: name.clone(),
                ty: ty.clone(),
                reset: reset.as_ref().map(ElabRegReset::from),
                span: *span,
            },
            HirStmt::Drive {
                target,
                value,
                span,
            } => Self::Drive {
                target: ElabExpr::from(target),
                value: ElabExpr::from(value),
                span: *span,
            },
            HirStmt::Next { name, value, span } => Self::Next {
                name: name.clone(),
                value: ElabExpr::from(value),
                span: *span,
            },
            HirStmt::While { span, .. } => Self::While { span: *span },
            HirStmt::ElabIf {
                cond,
                then_block,
                else_block,
                span,
            } => Self::ElabIf {
                cond: ElabExpr::from(cond),
                then_block: ElabBlock::from(then_block),
                else_block: else_block.as_ref().map(ElabBlock::from),
                span: *span,
            },
            HirStmt::ElabFor {
                name,
                range,
                body,
                span,
                ..
            } => Self::ElabFor {
                name: name.clone(),
                range: ElabExpr::from(range),
                body: ElabBlock::from(body),
                span: *span,
            },
            HirStmt::Expr(expr) => Self::Expr(ElabExpr::from(expr)),
            HirStmt::Return(_, span) => Self::Return(*span),
            _ => Self::Error { span: value.span() },
        }
    }
}

#[derive(Clone)]
#[non_exhaustive]
pub(crate) struct ElabRegReset {
    pub(crate) mode: Option<syl_hir::HirResetMode>,
    pub(crate) polarity: Option<syl_hir::HirResetPolarity>,
    pub(crate) domain: Option<ElabExpr>,
    pub(crate) value: ElabExpr,
    pub(crate) span: Span,
}

impl From<&HirRegReset> for ElabRegReset {
    fn from(value: &HirRegReset) -> Self {
        Self {
            mode: value.mode,
            polarity: value.polarity,
            domain: value.domain.as_ref().map(ElabExpr::from),
            value: ElabExpr::from(&value.value),
            span: value.span,
        }
    }
}

#[derive(Clone)]
#[non_exhaustive]
pub(crate) struct ElabExpr {
    pub(crate) id: ExprId,
    pub(crate) node: ElabExprNode,
    pub(crate) span: Span,
}

impl ElabExpr {
    pub(crate) fn wire_name(&self) -> Option<&str> {
        match &self.node {
            ElabExprNode::Ident(name) => Some(name),
            ElabExprNode::Group(inner) => inner.wire_name(),
            _ => None,
        }
    }

    pub(crate) fn id(&self) -> ExprId {
        self.id
    }

    pub(crate) fn span(&self) -> Span {
        self.span
    }
}

impl From<&HirBodyExpr> for ElabExpr {
    fn from(value: &HirBodyExpr) -> Self {
        let node = match &value.node {
            HirExprNode::Ident(name) => ElabExprNode::Ident(name.clone()),
            HirExprNode::Int(value) => ElabExprNode::Int(*value),
            HirExprNode::Str(value) => ElabExprNode::Str(value.clone()),
            HirExprNode::Bool(value) => ElabExprNode::Bool(*value),
            HirExprNode::Unary { op, expr } => ElabExprNode::Unary {
                op: MirUnaryOp::from(*op),
                expr: Box::new(ElabExpr::from(expr.as_ref())),
            },
            HirExprNode::Binary { op, left, right } => ElabExprNode::Binary {
                op: MirBinaryOp::from(*op),
                left: Box::new(ElabExpr::from(left.as_ref())),
                right: Box::new(ElabExpr::from(right.as_ref())),
            },
            HirExprNode::Call { callee, args } => ElabExprNode::Call {
                callee: Box::new(ElabExpr::from(callee.as_ref())),
                args: args.iter().map(ElabCallArg::from).collect(),
            },
            HirExprNode::GenericApp { callee, args } => ElabExprNode::GenericApp {
                callee: Box::new(ElabExpr::from(callee.as_ref())),
                args: args.clone(),
            },
            HirExprNode::Aggregate { ty, fields } => ElabExprNode::Aggregate {
                ty: ty.as_ref().clone(),
                fields: fields.iter().map(ElabNamedExpr::from).collect(),
            },
            HirExprNode::Field { base, field } => ElabExprNode::Field {
                base: Box::new(ElabExpr::from(base.as_ref())),
                field: field.clone(),
            },
            HirExprNode::Index { base, index } => ElabExprNode::Index {
                base: Box::new(ElabExpr::from(base.as_ref())),
                index: Box::new(ElabExpr::from(index.as_ref())),
            },
            HirExprNode::Group(expr) => {
                ElabExprNode::Group(Box::new(ElabExpr::from(expr.as_ref())))
            }
            HirExprNode::Block(block) => ElabExprNode::Block(ElabBlock::from(block)),
            HirExprNode::Match { expr, arms } => ElabExprNode::Match {
                expr: Box::new(ElabExpr::from(expr.as_ref())),
                arms: arms.iter().map(ElabMatchArm::from).collect(),
            },
            HirExprNode::Select { mode, arms } => ElabExprNode::Select {
                mode: *mode,
                arms: arms.iter().map(ElabSelectArm::from).collect(),
            },
            HirExprNode::Place {
                callee,
                args,
                inplace,
            } => ElabExprNode::Place {
                callee: Box::new(ElabExpr::from(callee.as_ref())),
                args: args.iter().map(ElabCallArg::from).collect(),
                inplace: *inplace,
            },
            HirExprNode::CompileError { message } => ElabExprNode::CompileError {
                message: Box::new(ElabExpr::from(message.as_ref())),
            },
            HirExprNode::Range { start, end } => ElabExprNode::Range {
                start: Box::new(ElabExpr::from(start.as_ref())),
                end: Box::new(ElabExpr::from(end.as_ref())),
            },
            HirExprNode::For {
                name, range, body, ..
            } => ElabExprNode::For {
                name: name.clone(),
                range: Box::new(ElabExpr::from(range.as_ref())),
                body: ElabBlock::from(body),
            },
            HirExprNode::Unsupported => ElabExprNode::Unsupported,
            _ => ElabExprNode::Unsupported,
        };
        Self {
            id: value.id(),
            node,
            span: value.span(),
        }
    }
}

#[derive(Clone)]
#[non_exhaustive]
pub(crate) enum ElabExprNode {
    Ident(String),
    Int(u128),
    Str(String),
    Bool(bool),
    Unary {
        op: MirUnaryOp,
        expr: Box<ElabExpr>,
    },
    Binary {
        op: MirBinaryOp,
        left: Box<ElabExpr>,
        right: Box<ElabExpr>,
    },
    Call {
        callee: Box<ElabExpr>,
        args: Vec<ElabCallArg>,
    },
    GenericApp {
        callee: Box<ElabExpr>,
        args: Vec<MirTypeRef>,
    },
    Aggregate {
        ty: MirTypeRef,
        fields: Vec<ElabNamedExpr>,
    },
    Field {
        base: Box<ElabExpr>,
        field: String,
    },
    Index {
        base: Box<ElabExpr>,
        index: Box<ElabExpr>,
    },
    Group(Box<ElabExpr>),
    Block(ElabBlock),
    Match {
        expr: Box<ElabExpr>,
        arms: Vec<ElabMatchArm>,
    },
    Select {
        mode: MirSelectMode,
        arms: Vec<ElabSelectArm>,
    },
    Place {
        callee: Box<ElabExpr>,
        args: Vec<ElabCallArg>,
        inplace: bool,
    },
    For {
        name: String,
        range: Box<ElabExpr>,
        body: ElabBlock,
    },
    CompileError {
        message: Box<ElabExpr>,
    },
    Range {
        start: Box<ElabExpr>,
        end: Box<ElabExpr>,
    },
    Unsupported,
}

#[derive(Clone)]
#[non_exhaustive]
pub(crate) struct ElabNamedExpr {
    pub(crate) name: String,
    pub(crate) value: ElabExpr,
}

impl From<&HirNamedExpr> for ElabNamedExpr {
    fn from(value: &HirNamedExpr) -> Self {
        Self {
            name: value.name.clone(),
            value: ElabExpr::from(&value.value),
        }
    }
}

#[derive(Clone)]
#[non_exhaustive]
pub(crate) struct ElabCallArg {
    pub(crate) format: Option<Vec<syl_hir::FormatPart<ElabExpr>>>,
    pub(crate) name: Option<String>,
    pub(crate) value: ElabExpr,
    pub(crate) span: Span,
}

impl From<&HirCallArg> for ElabCallArg {
    fn from(value: &HirCallArg) -> Self {
        Self {
            format: value
                .format
                .as_ref()
                .and_then(|r| r.as_ref().ok())
                .map(|parts| {
                    parts
                        .iter()
                        .map(|part| part.map(|expr| ElabExpr::from(expr)))
                        .collect()
                }),
            name: value.name.clone(),
            value: ElabExpr::from(&value.value),
            span: value.span(),
        }
    }
}

#[derive(Clone)]
#[non_exhaustive]
pub(crate) struct ElabMatchArm {
    pub(crate) pattern: MirPattern,
    pub(crate) value: ElabExpr,
}

impl From<&HirMatchArm> for ElabMatchArm {
    fn from(value: &HirMatchArm) -> Self {
        Self {
            pattern: value.pattern.clone(),
            value: ElabExpr::from(&value.value),
        }
    }
}

#[derive(Clone)]
#[non_exhaustive]
pub(crate) struct ElabSelectArm {
    pub(crate) pattern: ElabExpr,
    pub(crate) value: ElabExpr,
}

impl From<&HirSelectArm> for ElabSelectArm {
    fn from(value: &HirSelectArm) -> Self {
        Self {
            pattern: ElabExpr::from(&value.pattern),
            value: ElabExpr::from(&value.value),
        }
    }
}
