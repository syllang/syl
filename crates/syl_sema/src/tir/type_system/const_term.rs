use super::TypePhaseChecker;
use crate::{
    hir::HirLocalKind,
    hir::view::HirDesignViewExt,
    ir::mir::{MirConstExpr, MirConstExprFacts, MirTypeRef},
};
use syl_hir::{DefId, HirBodyExpr, LocalId, MirBinaryOp, math::NatBuiltin};

#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum TirConstTerm {
    Unknown,
    NatLiteral(u64),
    BoolLiteral(bool),
    // Equality includes semantic resolution so same labels from different locals do not collapse.
    Named {
        name: String,
        resolution: Option<TirConstResolution>,
    },
    /// A dimension intrinsic with unresolved operands. Each operand keeps
    /// its own binding, even across calls that rename generic parameters.
    Builtin {
        name: String,
        args: Vec<Self>,
    },
    /// Arithmetic from a dependent parameter default or local dimension.
    Binary {
        op: MirBinaryOp,
        left: Box<Self>,
        right: Box<Self>,
    },
    Expr {
        label: String,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum TirConstResolution {
    Def(DefId),
    Local(LocalId),
}

impl TirConstTerm {
    fn builtin(name: &str, args: Vec<Self>) -> Self {
        let Some(op) = NatBuiltin::resolve(name) else {
            return Self::Unknown;
        };
        if let Some(values) = args
            .iter()
            .map(|a| match a {
                Self::NatLiteral(n) => Some(*n),
                _ => None,
            })
            .collect::<Option<Vec<_>>>()
            && let Some(n) = op.evaluate(&values)
        {
            return if op == NatBuiltin::IsPow2 {
                Self::BoolLiteral(n != 0)
            } else {
                Self::NatLiteral(n)
            };
        }
        if matches!(op, NatBuiltin::Min | NatBuiltin::Max)
            && let [a, b] = args.as_slice()
            && a == b
        {
            return a.clone();
        }
        Self::Builtin {
            name: name.into(),
            args,
        }
    }

    pub(in crate::tir) fn binary(op: MirBinaryOp, left: Self, right: Self) -> Self {
        if let (Self::NatLiteral(a), Self::NatLiteral(b)) = (&left, &right)
            && let Some(n) = op.eval_nat(*a, *b)
        {
            return Self::NatLiteral(n);
        }
        // Matching scales need no alignment. Only simplify exact identities,
        // leaving invalid concrete arithmetic to the checked evaluator.
        if op == MirBinaryOp::Sub && left == right && !left.invalid_dimension() {
            return Self::NatLiteral(0);
        }
        // Repeated doubling is common in packed widths. Represent the
        // operand once, keeping the same checked arithmetic as addition.
        if op == MirBinaryOp::Add && left == right && !matches!(left, Self::Unknown) {
            return Self::binary(MirBinaryOp::Mul, left, Self::NatLiteral(2));
        }
        if matches!(op, MirBinaryOp::Add | MirBinaryOp::Sub) && right == Self::NatLiteral(0) {
            return left;
        }
        if (op == MirBinaryOp::Add && left == Self::NatLiteral(0))
            || (op == MirBinaryOp::Mul && left == Self::NatLiteral(1))
        {
            return right;
        }
        if op == MirBinaryOp::Mul && right == Self::NatLiteral(1) {
            return left;
        }
        Self::Binary {
            op,
            left: Box::new(left),
            right: Box::new(right),
        }
    }

    // Folding keeps an invalid operation intact. Never pass a failed
    // calculation down as if another parameter could still resolve it.
    pub(in crate::tir) fn invalid_dimension(&self) -> bool {
        match self {
            Self::Builtin { args, .. } => {
                args.iter().all(|arg| matches!(arg, Self::NatLiteral(_)))
                    || args.iter().any(Self::invalid_dimension)
            }
            Self::Binary { op, left, right } => {
                matches!(
                    (op, &**right),
                    (MirBinaryOp::Div | MirBinaryOp::Rem, Self::NatLiteral(0))
                ) || matches!(
                    (&**left, &**right),
                    (Self::NatLiteral(_), Self::NatLiteral(_))
                ) || left.invalid_dimension()
                    || right.invalid_dimension()
            }
            _ => false,
        }
    }

    pub(super) fn map_operands(&self, map: impl Fn(&Self) -> Self) -> Self {
        match self {
            Self::Builtin { name, args } => Self::builtin(name, args.iter().map(map).collect()),
            Self::Binary { op, left, right } => Self::binary(*op, map(left), map(right)),
            other => other.clone(),
        }
    }

    pub(crate) fn remap_ids(
        &self,
        def_of: &impl Fn(DefId) -> Option<DefId>,
        local_of: &impl Fn(LocalId) -> Option<LocalId>,
    ) -> Self {
        match self {
            Self::Named { name, resolution } => Self::Named {
                name: name.clone(),
                resolution: resolution.and_then(|resolution| match resolution {
                    TirConstResolution::Def(id) => def_of(id).map(TirConstResolution::Def),
                    TirConstResolution::Local(id) => local_of(id).map(TirConstResolution::Local),
                }),
            },
            other => other.map_operands(|arg| arg.remap_ids(def_of, local_of)),
        }
    }

    pub(in crate::tir) fn default_nat(&self, checker: &TypePhaseChecker) -> Option<u64> {
        match self {
            Self::Named {
                resolution: Some(TirConstResolution::Local(id)),
                ..
            } => checker.generic_defaults.get(id).copied(),
            Self::Builtin { name, args } => NatBuiltin::resolve(name)?.evaluate(
                &args
                    .iter()
                    .map(|a| checker.term_value(a))
                    .collect::<Option<Vec<_>>>()?,
            ),
            Self::Binary { op, left, right } => {
                op.eval_nat(checker.term_value(left)?, checker.term_value(right)?)
            }
            _ => None,
        }
    }

    pub fn label(&self) -> String {
        match self {
            Self::Unknown => "<unknown>".to_string(),
            Self::NatLiteral(value) => value.to_string(),
            Self::BoolLiteral(value) => value.to_string(),
            Self::Named { name, .. } => name.clone(),
            Self::Builtin { name, args } => format!(
                "{name}({})",
                args.iter().map(Self::label).collect::<Vec<_>>().join(", ")
            ),
            Self::Binary { op, left, right } => {
                format!("({left} {} {right})", <&'static str>::from(*op))
            }
            Self::Expr { label } => label.clone(),
        }
    }

    pub(in crate::tir) fn local(&self) -> Option<LocalId> {
        match self {
            Self::Named {
                resolution: Some(TirConstResolution::Local(id)),
                ..
            } => Some(*id),
            _ => None,
        }
    }
}

#[non_exhaustive]
pub(crate) struct TirConstTermResolver<'checker> {
    checker: &'checker TypePhaseChecker,
    owner: DefId,
}

impl<'checker> TirConstTermResolver<'checker> {
    pub(crate) fn new(checker: &'checker TypePhaseChecker, owner: DefId) -> Self {
        Self { checker, owner }
    }

    pub(crate) fn resolve_mir_type_ref(&self, ty: &MirTypeRef) -> TirConstTerm {
        if let Some(path) = ty.path() {
            let Some(name) = path.last() else {
                return TirConstTerm::Unknown;
            };
            if let Ok(value) = name.parse::<u64>() {
                return TirConstTerm::NatLiteral(value);
            }
            if let Some(TirConstResolution::Local(id)) = self.resolve_mir_type_path(path, ty) {
                if let Some(term) = self.checker.local_widths.get(&id) {
                    return term.clone();
                }
                if let Some(n) = self.checker.local_nats.get(&id) {
                    return TirConstTerm::NatLiteral(*n);
                }
            }
            return match name.as_str() {
                "true" => TirConstTerm::BoolLiteral(true),
                "false" => TirConstTerm::BoolLiteral(false),
                _ => TirConstTerm::Named {
                    name: name.clone(),
                    resolution: self.resolve_mir_type_path(path, ty),
                },
            };
        }
        if ty.type_name() == Some("bits_of")
            && let Some([arg]) = ty.args()
            && let Ok(t) = self.checker.type_from_mir_type_ref(self.owner, arg)
            && let Some(term) = self.checker.packed_term(&t)
        {
            return term;
        }
        // The declaration's default is a bound, not the identity of a
        // parameter that its caller can override.
        if let (Some(name), Some(args)) = (ty.type_name(), ty.args())
            && NatBuiltin::resolve(name).is_some()
        {
            return TirConstTerm::builtin(
                name,
                args.iter()
                    .map(|arg| {
                        self.checker
                            .evaluated_const_term(&self.resolve_mir_type_ref(arg))
                    })
                    .collect(),
            );
        }
        if let Some(n) = self.checker.type_nat(self.owner, ty) {
            return TirConstTerm::NatLiteral(n);
        }
        TirConstTerm::Expr {
            label: self.checker.mir_type_label(self.owner, ty),
        }
    }

    pub(in crate::tir) fn nat_argument(&self, expr: &HirBodyExpr) -> Option<TirConstTerm> {
        let arg = MirTypeRef::nat_argument(expr)?;
        self.resolve_dimension(arg.nat_expr()?, true)
    }

    fn resolve_dimension(&self, expr: &MirConstExpr, natural: bool) -> Option<TirConstTerm> {
        if let Some(n) = expr.nat_value() {
            return Some(TirConstTerm::NatLiteral(n));
        }
        if let Some(name) = expr.ident() {
            let arg = MirTypeRef::path_type(vec![name.into()], expr.span());
            return Some(
                self.checker
                    .evaluated_const_term(&self.resolve_mir_type_ref(&arg)),
            );
        }
        if let Some((name, args)) = expr.builtin() {
            return Some(TirConstTerm::builtin(
                name,
                args.iter()
                    .map(|arg| self.resolve_dimension(arg, natural))
                    .collect::<Option<_>>()?,
            ));
        }
        let (op, left, right) = expr.binary()?;
        let left = self.resolve_dimension(left, natural)?;
        let right = self.resolve_dimension(right, natural)?;
        // A natural default clamps subtraction at zero. A literal array
        // dimension instead requires checked arithmetic at every step.
        let left = if natural
            && op == MirBinaryOp::Sub
            && right != TirConstTerm::NatLiteral(0)
            && left != right
            && !matches!(&left, TirConstTerm::Builtin { name, args }
                if name == "max" && args.contains(&right))
        {
            TirConstTerm::builtin("max", vec![left, right.clone()])
        } else {
            left
        };
        Some(TirConstTerm::binary(op, left, right))
    }

    pub(crate) fn resolve_mir_const_expr(&self, expr: &MirConstExpr) -> TirConstTerm {
        if let Some(value) = expr.bool_value() {
            return TirConstTerm::BoolLiteral(value);
        }
        if let Some(name) = expr.ident() {
            return self
                .resolve_mir_type_ref(&MirTypeRef::path_type(vec![name.into()], expr.span()));
        }
        // A compound array length may spell out a deferred default in
        // the caller, or name the same expression through a local alias.
        self.resolve_dimension(expr, false)
            .unwrap_or_else(|| TirConstTerm::Expr {
                label: expr.fact_key(),
            })
    }

    fn resolve_mir_type_path(
        &self,
        path: &[String],
        ty: &MirTypeRef,
    ) -> Option<TirConstResolution> {
        match path {
            [name] => self
                .resolve_owner_generic_or_param(name, ty.span().start)
                .or_else(|| {
                    self.checker
                        .hir
                        .resolve_def_id(self.owner, name)
                        .map(TirConstResolution::Def)
                }),
            _ => self
                .checker
                .hir
                .type_def_for_mir_type(self.owner, ty)
                .map(TirConstResolution::Def),
        }
    }

    fn resolve_owner_generic_or_param(&self, name: &str, at: usize) -> Option<TirConstResolution> {
        self.checker
            .hir
            .locals()
            .iter()
            .rev()
            .find(|local| {
                local.owner == self.owner
                    && local.name == name
                    && (local.span.start <= at || matches!(local.kind, HirLocalKind::Generic))
                    && matches!(
                        local.kind,
                        HirLocalKind::Generic
                            | HirLocalKind::Param
                            | HirLocalKind::Const
                            | HirLocalKind::Loop
                            | HirLocalKind::Var
                    )
            })
            .map(|local| TirConstResolution::Local(local.id))
    }
}

impl std::fmt::Display for TirConstTerm {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.label())
    }
}
