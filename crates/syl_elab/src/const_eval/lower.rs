use syl_hir::DefId;
use syl_sema::ActualFormalBinder;
use syl_sema::ir::const_mir::{ConstNamedExpr, ConstStructKind};
use syl_sema::tir::{TirConstTerm, TirType};

use super::{ConstEvalEnv, ConstKind, ConstValue, ConstValueElaborator};
use crate::{
    CompileError, ConstEvalError, TirError,
    const_mir::{ConstExpr, ConstFunction, ConstMirProgram},
    mir::{MirPattern, MirSelectMode, MirTypeRef},
    program::{ElabCallArg, ElabExpr, ElabExprNode, ElabNamedExpr, ElabProgram, ElabResolution},
};

impl ConstValueElaborator for ConstMirProgram {
    fn elab_value(
        &self,
        program: &ElabProgram,
        expr: &ElabExpr,
        env: &mut ConstEvalEnv,
    ) -> Result<ConstValue, CompileError> {
        let lowered = ElabConstLowerer::new(self, program, env).lower(expr)?;
        self.evaluator().expr_value(&lowered, env)
    }

    fn elab_bool(
        &self,
        program: &ElabProgram,
        expr: &ElabExpr,
        env: &mut ConstEvalEnv,
    ) -> Result<Option<bool>, CompileError> {
        match self.elab_value(program, expr, env)? {
            ConstValue::Bool(value) => Ok(Some(value)),
            ConstValue::Unknown(ConstKind::Bool) => Ok(None),
            ConstValue::Unknown(ConstKind::Nat) | ConstValue::Nat(_) | ConstValue::Unknown(_) => {
                Err(CompileError::lowering_at(
                    TirError::ElaborationIfRequiresBool,
                    expr.span(),
                ))
            }
            _ => Err(CompileError::lowering_at(
                TirError::ElaborationIfRequiresBool,
                expr.span(),
            )),
        }
    }

    fn require_elab_nat(
        &self,
        program: &ElabProgram,
        expr: &ElabExpr,
        env: &mut ConstEvalEnv,
        context: &str,
    ) -> Result<ConstValue, CompileError> {
        let value = match self.elab_value(program, expr, env) {
            Ok(value) => value,
            Err(CompileError::Lowering { kind, .. }) => {
                return Err(CompileError::lowering_at(
                    ConstEvalError::NotElaborationTimeExpression {
                        context: context.to_string(),
                        source: kind,
                    },
                    expr.span(),
                ));
            }
            Err(error) => return Err(error),
        };
        match value {
            ConstValue::Nat(_) | ConstValue::Unknown(ConstKind::Nat) => Ok(value),
            ConstValue::Bool(_) | ConstValue::Unknown(ConstKind::Bool) | ConstValue::Unknown(_) => {
                Err(CompileError::lowering_at(
                    TirError::RequiresNatExpression {
                        context: context.to_string(),
                    },
                    expr.span(),
                ))
            }
            _ => Err(CompileError::lowering_at(
                TirError::RequiresNatExpression {
                    context: context.to_string(),
                },
                expr.span(),
            )),
        }
    }

    fn kind_for_type(&self, ty: &MirTypeRef) -> Option<ConstKind> {
        self.evaluator().kind_for_type(ty)
    }

    fn lower_expr(
        &self,
        program: &ElabProgram,
        expr: &ElabExpr,
        env: &ConstEvalEnv,
    ) -> Result<ConstExpr, CompileError> {
        ElabConstLowerer::new(self, program, env).lower(expr)
    }

    fn function(&self, def: DefId) -> Option<&ConstFunction> {
        ConstMirProgram::function(self, def)
    }
}

#[non_exhaustive]
struct ElabConstLowerer<'program, 'env> {
    const_mir: &'program ConstMirProgram,
    program: &'program ElabProgram,
    env: &'env ConstEvalEnv,
    owner: Option<DefId>,
}

impl<'program, 'env> ElabConstLowerer<'program, 'env> {
    fn new(
        const_mir: &'program ConstMirProgram,
        program: &'program ElabProgram,
        env: &'env ConstEvalEnv,
    ) -> Self {
        Self {
            const_mir,
            program,
            env,
            owner: env.owner(),
        }
    }

    fn lower(&self, expr: &ElabExpr) -> Result<ConstExpr, CompileError> {
        let lowered = self.lower_node(expr)?;
        // A grouped name still names the declaration whose domain controls
        // its initializer. Other expressions may carry a local annotation.
        if matches!(expr.node, ElabExprNode::Group(_)) && expr.wire_name().is_some() {
            return Ok(lowered);
        }
        Ok(lowered.with_origin(expr.id()))
    }

    fn lower_node(&self, expr: &ElabExpr) -> Result<ConstExpr, CompileError> {
        match &expr.node {
            ElabExprNode::Ident(name) => self.ident_expr(expr, name),
            ElabExprNode::Int(value) => Ok(ConstExpr::integer(*value, expr.span())),
            ElabExprNode::Bool(value) => Ok(ConstExpr::bool_value(*value, expr.span())),
            ElabExprNode::Group(expr) | ElabExprNode::GenericApp { callee: expr, .. } => {
                self.lower(expr)
            }
            ElabExprNode::Unary { op, expr: inner } => {
                Ok(ConstExpr::unary(*op, self.lower(inner)?, expr.span()))
            }
            ElabExprNode::Binary { op, left, right } => Ok(ConstExpr::binary(
                *op,
                self.lower(left)?,
                self.lower(right)?,
                expr.span(),
            )),
            ElabExprNode::Call { callee, args } => self.call_expr(expr, callee, args),
            ElabExprNode::Aggregate { ty, fields } => self.aggregate_expr(expr, ty, fields),
            ElabExprNode::Field { base, field } => self.field_expr(expr, base, field),
            ElabExprNode::Match { expr: target, arms } => {
                let key = self.scalar_value(target)?;
                for arm in arms {
                    let matched = match (&key, &arm.pattern) {
                        (ConstValue::Word(word), pattern) => word
                            .matches_pattern(pattern)
                            .ok_or_else(|| self.invalid(target))?,
                        (ConstValue::Nat(a), MirPattern::Int(b, _)) => a == b,
                        (ConstValue::Nat(bits), MirPattern::NegativeInt(n, _)) => {
                            let Some(TirType::SInt {
                                width: TirConstTerm::NatLiteral(width @ 1..=64),
                            }) = self
                                .owner
                                .and_then(|owner| self.program.expr_type(owner, target))
                            else {
                                return Err(self.invalid(target));
                            };
                            // Const MIR carries the target's packed bits.
                            *bits == n.wrapping_neg() & (u64::MAX >> (64 - width))
                        }
                        (ConstValue::Bool(a), MirPattern::Bool(b, _)) => a == b,
                        (_, MirPattern::Wildcard(_)) => true,
                        _ => return Err(self.invalid(target)),
                    };
                    if matched {
                        return self.selected_value(&arm.value);
                    }
                }
                Err(self.invalid(expr))
            }
            ElabExprNode::Select { mode, arms } => {
                let mut selected = None;
                let is_default = |v: &ElabExpr| matches!(&v.node, ElabExprNode::Ident(name) if name == "default");
                let fallback = arms
                    .iter()
                    .rfind(|arm| is_default(&arm.pattern))
                    .ok_or_else(|| self.invalid(expr))?;
                for arm in arms {
                    if is_default(&arm.pattern) {
                        continue;
                    }
                    let matched = match self.scalar_value(&arm.pattern)? {
                        ConstValue::Bool(value) => value,
                        ConstValue::Nat(value) => value != 0,
                        ConstValue::Word(word) => !word.is_zero(),
                        // An unresolved guard may hide a later arm or default.
                        _ => return Err(self.invalid(&arm.pattern)),
                    };
                    if matched {
                        if *mode == MirSelectMode::Priority {
                            return self.selected_value(&arm.value);
                        }
                        // Leave overlapping unique guards in hardware so
                        // the simulator can report the violation.
                        if selected.replace(&arm.value).is_some() {
                            return Err(self.invalid(expr));
                        }
                    }
                }
                self.selected_value(selected.unwrap_or(&fallback.value))
            }
            ElabExprNode::Unsupported => Err(self.invalid(expr)),
            ElabExprNode::Str(_)
            | ElabExprNode::Index { .. }
            | ElabExprNode::Block(_)
            | ElabExprNode::Place { .. }
            | ElabExprNode::For { .. }
            | ElabExprNode::CompileError { .. }
            | ElabExprNode::Range { .. } => Err(self.invalid(expr)),
        }
    }

    fn scalar_value(&self, expr: &ElabExpr) -> Result<ConstValue, CompileError> {
        let lowered = self.lower(expr)?;
        self.const_mir
            .evaluator()
            .expr_value(&lowered, &mut self.env.clone())
    }

    fn selected_value(&self, value: &ElabExpr) -> Result<ConstExpr, CompileError> {
        // A name supplies the value of its own declaration. Preserve that
        // boundary before the surrounding match/select supplies a new type.
        if value.wire_name().is_some() {
            match self.scalar_value(value)? {
                ConstValue::Nat(n) => return Ok(ConstExpr::nat(n, value.span())),
                ConstValue::Word(word) => return Ok(ConstExpr::word(word, value.span())),
                ConstValue::Bool(b) => return Ok(ConstExpr::bool_value(b, value.span())),
                _ => {}
            }
        }
        self.lower(value)
    }

    fn ident_expr(&self, expr: &ElabExpr, name: &str) -> Result<ConstExpr, CompileError> {
        let mut scope = Self { ..*self };
        let mut value = expr;
        let mut local = name;
        // Only the original owner can see the caller's locals. Once a
        // global alias is followed, its initializer uses its own scope.
        for _ in 0..=self.program.consts.len() {
            if scope.owner == self.env.owner() {
                if let Some(value) = scope.materialized_struct_local(value, local) {
                    return Ok(value);
                }
                if self.env.value(local).is_some() {
                    return Ok(ConstExpr::named_local(local, value.span()));
                }
            }
            let Some((def, item)) = scope.resolved_const(value) else {
                return Err(CompileError::lowering_at(
                    ConstEvalError::UnknownElaborationIdentifier {
                        name: local.to_string(),
                    },
                    value.span(),
                ));
            };
            scope.owner = Some(def);
            value = &item.value;
            while let ElabExprNode::Group(inner) = &value.node {
                value = inner;
            }
            let ElabExprNode::Ident(next) = &value.node else {
                return scope.lower(value);
            };
            local = next;
        }
        Err(self.invalid(expr))
    }

    fn aggregate_expr(
        &self,
        expr: &ElabExpr,
        ty: &MirTypeRef,
        fields: &[ElabNamedExpr],
    ) -> Result<ConstExpr, CompileError> {
        let Some(owner) = self.owner else {
            return Err(self.invalid(expr));
        };
        let Some(def) = self
            .program
            .expr_type(owner, expr)
            .and_then(|ty| ty.definition())
            .or_else(|| self.resolved_type_def(owner, ty))
        else {
            return Err(self.invalid(expr));
        };
        let Some(kind) = self.const_mir.struct_kind(def) else {
            return Err(self.invalid(expr));
        };
        let fields = fields
            .iter()
            .map(|field| {
                self.lower(&field.value)
                    .map(|value| ConstNamedExpr::new(field.name.clone(), value))
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok(ConstExpr::aggregate(kind, fields, expr.span()))
    }

    fn field_expr(
        &self,
        expr: &ElabExpr,
        base: &ElabExpr,
        field: &str,
    ) -> Result<ConstExpr, CompileError> {
        if let Some(owner) = self.owner
            && let Some(value) = self.program.enum_variant_field_value(owner, base, field)
        {
            return Ok(ConstExpr::nat(value, expr.span()));
        }
        Ok(ConstExpr::field(
            self.lower(base)?,
            field.to_string(),
            expr.span(),
        ))
    }

    fn materialized_struct_local(&self, expr: &ElabExpr, name: &str) -> Option<ConstExpr> {
        let owner = self.owner?;
        let def = self
            .program
            .expr_type(owner, expr)
            .and_then(|ty| ty.definition())
            .or_else(|| match self.program.expr_resolution(owner, expr) {
                Some(ElabResolution::Local(local)) => self
                    .program
                    .local_type(local)
                    .and_then(|ty| ty.definition()),
                _ => None,
            })?;
        let kind = self.const_mir.struct_kind(def)?;
        self.materialize_struct_fields(kind, name, expr.span())
    }

    fn materialize_struct_fields(
        &self,
        kind: ConstStructKind,
        root: &str,
        span: syl_span::Span,
    ) -> Option<ConstExpr> {
        let fields = self
            .const_mir
            .struct_def(kind.def())?
            .fields()
            .iter()
            .map(|field| {
                let field_path = format!("{root}.{}", field.name());
                let value = match field.kind() {
                    Some(ConstKind::Struct(child)) => self
                        .materialize_struct_fields(child, &field_path, span)
                        .or_else(|| {
                            self.env
                                .value(&field_path)
                                .map(|_| ConstExpr::named_local(field_path.clone(), span))
                        })?,
                    _ => self
                        .env
                        .value(&field_path)
                        .map(|_| ConstExpr::named_local(field_path.clone(), span))?,
                };
                Some(ConstNamedExpr::new(field.name().to_string(), value))
            })
            .collect::<Option<Vec<_>>>()?;
        Some(ConstExpr::aggregate(kind, fields, span))
    }

    fn resolved_const(
        &self,
        expr: &ElabExpr,
    ) -> Option<(DefId, &'program crate::program::ElabConstItem)> {
        let owner = self.owner?;
        let Some(ElabResolution::Def(def)) = self.program.expr_resolution(owner, expr) else {
            return None;
        };
        self.program.const_by_def(def).map(|item| (def, item))
    }

    fn call_expr(
        &self,
        expr: &ElabExpr,
        callee: &ElabExpr,
        args: &[ElabCallArg],
    ) -> Result<ConstExpr, CompileError> {
        let Some(def) = self.const_function_def(callee) else {
            let name = CalleeName::new(callee).resolve();
            if name == "bits_of"
                && let ElabExprNode::GenericApp { args, .. } = &callee.node
                && let [ty] = args.as_slice()
                && let Some(owner) = self.owner
            {
                // A generic packed width remains a symbolic localparam in RTL.
                return Ok(match self.const_mir.packed_width(owner, ty) {
                    Some(width) => ConstExpr::nat(width, expr.span()),
                    None => ConstExpr::unknown(ConstKind::Nat, expr.span()),
                });
            }
            if let Some(op) = syl_hir::math::NatBuiltin::resolve(&name) {
                return Ok(ConstExpr::math(
                    op,
                    args.iter()
                        .map(|a| self.lower(&a.value))
                        .collect::<Result<_, _>>()?,
                    expr.span(),
                ));
            }
            if let [arg] = args
                && syl_hir::math::is_bit_builtin(&name)
                && name != "unpack"
            {
                let width = match &callee.node {
                    ElabExprNode::GenericApp { args, .. } => {
                        let [width] = args.as_slice() else {
                            return Err(self.invalid(callee));
                        };
                        Some(
                            self.conversion_width(expr, width)
                                .ok_or_else(|| self.invalid(callee))?,
                        )
                    }
                    _ => None,
                };
                if let Some(converted) =
                    ConstExpr::conversion(&name, width, self.lower(&arg.value)?, expr.span())
                {
                    return Ok(converted);
                }
            }
            return Err(CompileError::lowering_at(
                ConstEvalError::UnknownElaborationIdentifier {
                    name: CalleeName::new(callee).resolve(),
                },
                callee.span(),
            ));
        };
        let Some(function) = self.const_mir.function(def) else {
            return Err(CompileError::lowering_at(
                ConstEvalError::UnknownElaborationIdentifier {
                    name: self
                        .program
                        .def_name(def)
                        .unwrap_or("<unknown>")
                        .to_string(),
                },
                callee.span(),
            ));
        };
        let actuals = args
            .iter()
            .map(|arg| (arg.name.as_deref(), arg.span, &arg.value));
        let ordered = ActualFormalBinder::new(function.params())
            .bind_in_order(function.name(), actuals)?
            .ok_or_else(|| self.invalid(expr))?;
        let values = ordered
            .into_iter()
            .map(|value| self.lower(value))
            .collect::<Result<_, _>>()?;
        Ok(ConstExpr::call(def, values, expr.span()))
    }

    fn conversion_width(&self, expr: &ElabExpr, arg: &MirTypeRef) -> Option<u64> {
        if let Some(n) = arg.path_name().and_then(|name| name.parse().ok()) {
            return Some(n);
        }
        // The checker already resolved local widths in the conversion's
        // declaration scope, including nested type arguments such as max(1,W).
        if let Some(TirType::UInt { width } | TirType::SInt { width } | TirType::Bits { width }) =
            self.program.expr_type(self.owner?, expr)
            && let TirConstTerm::NatLiteral(width) = width
        {
            return Some(*width);
        }
        // A width argument can name a package constant or a symbolic
        // generic. Use the same resolution as a packed type declaration.
        let bits = MirTypeRef::path_type(vec!["Bits".into()], arg.span());
        let ty = MirTypeRef::generic_type(bits, vec![arg.clone()], arg.span());
        self.const_mir.packed_width(self.owner?, &ty)
    }

    fn const_function_def(&self, callee: &ElabExpr) -> Option<DefId> {
        let owner = self.owner?;
        let root = CalleeRoot::new(callee).resolve()?;
        let Some(ElabResolution::Def(def)) = self.program.expr_resolution(owner, root) else {
            return None;
        };
        Some(def)
    }

    fn resolved_type_def(&self, owner: DefId, ty: &MirTypeRef) -> Option<DefId> {
        if let Some(path) = ty.path() {
            return match path {
                [name] => self.program.resolve_def_id(owner, name),
                _ => self.program.canonical_def_id(path),
            };
        }
        if let Some(base) = ty.generic_base() {
            return self.resolved_type_def(owner, base);
        }
        if let Some((base, _)) = ty.view_select() {
            return self.resolved_type_def(owner, base);
        }
        if let Some((_, elem)) = ty.array() {
            return self.resolved_type_def(owner, elem);
        }
        None
    }

    fn invalid(&self, expr: &ElabExpr) -> CompileError {
        CompileError::lowering_at(ConstEvalError::InvalidElaborationExpression, expr.span())
    }
}

#[non_exhaustive]
struct CalleeRoot<'a> {
    callee: &'a ElabExpr,
}

impl<'a> CalleeRoot<'a> {
    fn new(callee: &'a ElabExpr) -> Self {
        Self { callee }
    }

    fn resolve(&self) -> Option<&'a ElabExpr> {
        let mut current = self.callee;
        loop {
            match &current.node {
                ElabExprNode::Ident(_) => return Some(current),
                ElabExprNode::GenericApp { callee, .. } | ElabExprNode::Group(callee) => {
                    current = callee;
                }
                _ => return None,
            }
        }
    }
}

#[non_exhaustive]
struct CalleeName<'a> {
    callee: &'a ElabExpr,
}

impl<'a> CalleeName<'a> {
    fn new(callee: &'a ElabExpr) -> Self {
        Self { callee }
    }

    fn resolve(&self) -> String {
        CalleeRoot::new(self.callee)
            .resolve()
            .and_then(|expr| match &expr.node {
                ElabExprNode::Ident(name) => Some(name.clone()),
                _ => None,
            })
            .unwrap_or_else(|| "<expression>".to_string())
    }
}
