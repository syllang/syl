//! Relocate a cached arena without rebuilding resolutions or changing any IDs.
//! Walk both arena indices and the payload copies read by elaboration.
use super::type_ref::{MirConstExprKind, MirTypeKind};
use super::*;
use syl_syntax::parser::FormatPart;

type Mapper<'a> = &'a dyn Fn(Span) -> Span;
trait Relocate {
    fn relocate(&mut self, map: Mapper<'_>);
}
impl Relocate for Span {
    fn relocate(&mut self, map: Mapper<'_>) {
        *self = map(*self);
    }
}
impl<T: Relocate> Relocate for Vec<T> {
    fn relocate(&mut self, map: Mapper<'_>) {
        for item in self {
            item.relocate(map);
        }
    }
}
impl<T: Relocate> Relocate for Option<T> {
    fn relocate(&mut self, map: Mapper<'_>) {
        if let Some(item) = self {
            item.relocate(map);
        }
    }
}
impl<T: Relocate> Relocate for Box<T> {
    fn relocate(&mut self, map: Mapper<'_>) {
        self.as_mut().relocate(map);
    }
}
impl<K, T: Relocate> Relocate for BTreeMap<K, T> {
    fn relocate(&mut self, map: Mapper<'_>) {
        for item in self.values_mut() {
            item.relocate(map);
        }
    }
}

macro_rules! fields {
    ($($ty:ty => $($field:ident),+;)+) => {$(
        impl Relocate for $ty {
            fn relocate(&mut self, map:Mapper<'_>) {
                $(self.$field.relocate(map);)+
            }
        }
    )+};
}

fields! {
    HirDesign => packages, imports, defs, locals, exprs, field_accesses, type_refs, member_decls, consts, fns, enums, enum_variants, structs, bundles, interfaces, maps, callables;
    HirPackage => span;
    HirImport => span;
    HirDef => span;
    HirLocal => span;
    HirExpr => span;
    HirFieldAccess => span,base;
    HirTypeRef => span,ty;
    HirMemberDecl => span,kind;
    HirConstItem => span,ty,value;
    HirFnItem => span,params,ret_ty,body;
    HirEnumItem => span,width,variants;
    HirEnumVariant => span;
    HirEnumVariantDecl => span,value;
    HirStructItem => span,generics,fields;
    HirBundleItem => span,generics,fields,attrs;
    HirInterfaceItem => span,generics,fields,views;
    HirMapItem => span,generics,params,ret_ty,body;
    HirCallableItem => span,attrs,generics,params,ports,result,body;
    HirExternCellItem => span,attrs,generics,params,ports,result;
    HirAttribute => span,args;
    HirFieldDecl => span,ty;
    HirViewDecl => span,name_span,fields;
    HirViewField => span,name_span;
    HirPortDecl => span,ty;
    HirSignatureGenericParam => span,kind,default;
    HirSignatureParam => span,ty;
    HirSignatureResultBinding => span,ty;
    item::HirReturnType => ty;
    HirBlock => span,stmts,tail;
    HirRegReset => span,domain,value;
    HirBodyExpr => span,node;
    HirMatchArm => pattern,value;
    HirSelectArm => pattern,value;
    HirNamedExpr => span,value;
    MirTypeRef => span,kind;
    MirConstExpr => span,kind;
}

impl HirDesign {
    /// Translate every source location in a private copy of this design.
    pub fn relocated(&self, map: &dyn Fn(Span) -> Span) -> Self {
        let mut copy = self.clone();
        copy.relocate(map);
        copy
    }
}
impl Relocate for HirMemberKind {
    fn relocate(&mut self, map: Mapper<'_>) {
        if let Self::Field { ty } = self {
            ty.relocate(map);
        }
    }
}
impl Relocate for HirCallable {
    fn relocate(&mut self, map: Mapper<'_>) {
        match self {
            Self::Cell(item) => item.relocate(map),
            Self::Extern(item) => item.relocate(map),
        }
    }
}
impl Relocate for HirCallArg {
    fn relocate(&mut self, map: Mapper<'_>) {
        self.span.relocate(map);
        self.value.relocate(map);
        self.label_spans.relocate(map);
        match &mut self.format {
            Some(Ok(parts)) => {
                for part in parts {
                    if let FormatPart::Capture { expr, .. } = part {
                        expr.relocate(map);
                    }
                }
            }
            Some(Err(d)) => {
                d.span.relocate(map);
                for related in &mut d.related {
                    related.span.relocate(map);
                }
            }
            None => {}
        }
    }
}
impl Relocate for MirPattern {
    fn relocate(&mut self, map: Mapper<'_>) {
        match self {
            Self::Wildcard(s)
            | Self::Ident(_, s)
            | Self::Int(_, s)
            | Self::NegativeInt(_, s)
            | Self::Bool(_, s)
            | Self::Path(_, s)
            | Self::Unsupported(s) => s.relocate(map),
        }
    }
}
impl Relocate for MirConstExprKind {
    fn relocate(&mut self, map: Mapper<'_>) {
        match self {
            Self::Builtin { args, .. } => args.relocate(map),
            Self::Unary { expr, .. } => expr.relocate(map),
            Self::Binary { left, right, .. } => {
                left.relocate(map);
                right.relocate(map);
            }
            Self::Ident(_)
            | Self::BoundIdent(_)
            | Self::Bool(_)
            | Self::Nat(_)
            | Self::Unsupported => {}
        }
    }
}
impl Relocate for MirTypeKind {
    fn relocate(&mut self, map: Mapper<'_>) {
        match self {
            Self::Array { len, elem } => {
                len.relocate(map);
                elem.relocate(map);
            }
            Self::Generic { base, args } => {
                base.relocate(map);
                args.relocate(map);
            }
            Self::NatExpr(expr) => expr.relocate(map),
            Self::ViewSelect { base, .. } => base.relocate(map),
            Self::Path(_) | Self::Unsupported => {}
        }
    }
}
impl Relocate for HirExprNode {
    fn relocate(&mut self, map: Mapper<'_>) {
        match self {
            Self::Unary { expr, .. }
            | Self::Group(expr)
            | Self::CompileError { message: expr }
            | Self::Field { base: expr, .. } => expr.relocate(map),
            Self::Binary { left, right, .. }
            | Self::Index {
                base: left,
                index: right,
            }
            | Self::Range {
                start: left,
                end: right,
            } => {
                left.relocate(map);
                right.relocate(map);
            }
            Self::Place { callee, args, .. } | Self::Call { callee, args } => {
                callee.relocate(map);
                args.relocate(map);
            }
            Self::GenericApp { callee, args } => {
                callee.relocate(map);
                args.relocate(map);
            }
            Self::Aggregate { ty, fields } => {
                ty.relocate(map);
                fields.relocate(map);
            }
            Self::Block(block) => block.relocate(map),
            Self::Match { expr, arms } => {
                expr.relocate(map);
                arms.relocate(map);
            }
            Self::Select { arms, .. } => arms.relocate(map),
            Self::For { range, body, .. } => {
                range.relocate(map);
                body.relocate(map);
            }
            Self::Ident(_) | Self::Int(_) | Self::Str(_) | Self::Bool(_) | Self::Unsupported => {}
        }
    }
}
impl Relocate for HirStmt {
    fn relocate(&mut self, map: Mapper<'_>) {
        match self {
            Self::Error { span } => span.relocate(map),
            Self::Mem {
                ty,
                span,
                attrs,
                init,
                ..
            } => {
                attrs.relocate(map);
                init.relocate(map);
                ty.relocate(map);
                span.relocate(map);
            }
            Self::Const {
                ty, value, span, ..
            } => {
                ty.relocate(map);
                value.relocate(map);
                span.relocate(map);
            }
            Self::Let {
                ty, value, span, ..
            }
            | Self::Var {
                ty, value, span, ..
            } => {
                ty.relocate(map);
                value.relocate(map);
                span.relocate(map);
            }
            Self::Signal {
                ty,
                value,
                span,
                attrs,
                ..
            } => {
                attrs.relocate(map);
                ty.relocate(map);
                value.relocate(map);
                span.relocate(map);
            }
            Self::Reg {
                ty,
                reset,
                span,
                attrs,
                ..
            } => {
                attrs.relocate(map);
                ty.relocate(map);
                reset.relocate(map);
                span.relocate(map);
            }
            Self::Assign {
                target,
                value,
                span,
            }
            | Self::Drive {
                target,
                value,
                span,
            } => {
                target.relocate(map);
                value.relocate(map);
                span.relocate(map);
            }
            Self::Next { value, span, .. } => {
                value.relocate(map);
                span.relocate(map);
            }
            Self::While { cond, body, span }
            | Self::ElabFor {
                range: cond,
                body,
                span,
                ..
            } => {
                cond.relocate(map);
                body.relocate(map);
                span.relocate(map);
            }
            Self::ElabIf {
                cond,
                then_block,
                else_block,
                span,
            } => {
                cond.relocate(map);
                then_block.relocate(map);
                else_block.relocate(map);
                span.relocate(map);
            }
            Self::Expr(expr) => expr.relocate(map),
            Self::Return(value, span) => {
                value.relocate(map);
                span.relocate(map);
            }
        }
    }
}
