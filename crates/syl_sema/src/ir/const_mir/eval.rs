use crate::{
    CompileError, ConstEvalError, LoweringError, TirError,
    ir::{
        const_mir::{
            ConstExpr, ConstExprKind, ConstFunction, ConstFunctionStore, ConstKind,
            ConstMirProgram, ConstStmt, ConstStructFieldValue, ConstStructKind, ConstStructValue,
            ConstTypeOracle, ConstValue, Terminator,
        },
        mir::{MirBinaryOp, MirTypeRef, MirUnaryOp},
    },
};
use std::collections::BTreeMap;
use syl_hir::{DefId, ExprId, LocalId};
use syl_span::Span;

mod conversion;
mod word;

#[derive(Clone, Debug, Default)]
#[non_exhaustive]
pub struct ConstEvalEnv {
    bindings: BTreeMap<String, ConstValue>,
    owner: Option<DefId>,
}

impl ConstEvalEnv {
    pub fn with_owner(owner: Option<DefId>) -> Self {
        Self {
            bindings: BTreeMap::new(),
            owner,
        }
    }

    pub fn bind(&mut self, name: impl Into<String>, value: ConstValue) {
        self.bindings.insert(name.into(), value);
    }

    pub fn value(&self, name: &str) -> Option<ConstValue> {
        self.bindings.get(name).cloned()
    }

    pub fn owner(&self) -> Option<DefId> {
        self.owner
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct ConstCallKey {
    callee: DefId,
    args: Vec<ConstValue>,
}

#[non_exhaustive]
pub struct ConstEvaluator<'program> {
    program: &'program dyn ConstFunctionStore,
    oracle: &'program dyn ConstTypeOracle,
    program_layout: Option<&'program ConstMirProgram>,
    local_words: Option<&'program dyn Fn(LocalId) -> Option<ConstValue>>,
    call_stack: Vec<String>,
    step_check: Option<&'program dyn Fn(Span) -> bool>,
    step_limit: usize,
    remaining_steps: usize,
    word_budget: super::WordBudget,
    call_cache: BTreeMap<ConstCallKey, ConstValue>,
    expr_values: BTreeMap<ExprId, ConstValue>,
}

impl<'program> ConstEvaluator<'program> {
    pub fn new(program: &'program ConstMirProgram) -> Self {
        Self::with_program_layout(program, program, Some(program))
    }

    #[cfg(test)]
    fn with_dependencies(
        program: &'program dyn ConstFunctionStore,
        oracle: &'program dyn ConstTypeOracle,
    ) -> Self {
        Self::with_program_layout(program, oracle, None)
    }

    fn with_program_layout(
        program: &'program dyn ConstFunctionStore,
        oracle: &'program dyn ConstTypeOracle,
        program_layout: Option<&'program ConstMirProgram>,
    ) -> Self {
        let step_limit = super::STEP_LIMIT;
        Self {
            program,
            oracle,
            program_layout,
            local_words: None,
            call_stack: Vec::new(),
            step_check: None,
            step_limit,
            remaining_steps: step_limit,
            word_budget: super::WordBudget::default(),
            call_cache: BTreeMap::new(),
            expr_values: BTreeMap::new(),
        }
    }

    pub(super) fn with_step_check(mut self, check: &'program dyn Fn(Span) -> bool) -> Self {
        self.step_check = Some(check);
        self
    }

    pub(crate) fn with_local_words(
        mut self,
        lookup: &'program dyn Fn(LocalId) -> Option<ConstValue>,
    ) -> Self {
        self.local_words = Some(lookup);
        self
    }

    pub fn kind_for_type(&self, ty: &MirTypeRef) -> Option<ConstKind> {
        self.oracle.const_kind_for_type(ty)
    }

    pub fn expr_value(
        &mut self,
        expr: &ConstExpr,
        env: &mut ConstEvalEnv,
    ) -> Result<ConstValue, CompileError> {
        self.call_stack.clear();
        self.remaining_steps = self.step_limit;
        self.word_budget = super::WordBudget::default();
        self.expr_values.clear();
        self.mir_expr_value(expr, env)
    }

    pub fn recorded_expr_values(&self) -> &BTreeMap<ExprId, ConstValue> {
        &self.expr_values
    }

    fn binary_result(
        &self,
        op: MirBinaryOp,
        lhs: ConstValue,
        rhs: ConstValue,
        span: Span,
    ) -> Result<ConstValue, CompileError> {
        if matches!(lhs, ConstValue::Unknown(_)) || matches!(rhs, ConstValue::Unknown(_)) {
            return self.unknown_binary_value(op, lhs, rhs, span);
        }
        match (op, lhs, rhs) {
            (MirBinaryOp::Eq, ConstValue::Nat(a), ConstValue::Nat(b)) => {
                Ok(ConstValue::Bool(a == b))
            }
            (MirBinaryOp::Eq, ConstValue::Bool(a), ConstValue::Bool(b)) => {
                Ok(ConstValue::Bool(a == b))
            }
            (MirBinaryOp::Eq, ConstValue::Struct(a), ConstValue::Struct(b)) => {
                Ok(ConstValue::Bool(a == b))
            }
            (MirBinaryOp::NotEq, ConstValue::Nat(a), ConstValue::Nat(b)) => {
                Ok(ConstValue::Bool(a != b))
            }
            (MirBinaryOp::NotEq, ConstValue::Bool(a), ConstValue::Bool(b)) => {
                Ok(ConstValue::Bool(a != b))
            }
            (MirBinaryOp::NotEq, ConstValue::Struct(a), ConstValue::Struct(b)) => {
                Ok(ConstValue::Bool(a != b))
            }
            (MirBinaryOp::Lt, ConstValue::Nat(a), ConstValue::Nat(b)) => {
                Ok(ConstValue::Bool(a < b))
            }
            (MirBinaryOp::LtEq, ConstValue::Nat(a), ConstValue::Nat(b)) => {
                Ok(ConstValue::Bool(a <= b))
            }
            (MirBinaryOp::Gt, ConstValue::Nat(a), ConstValue::Nat(b)) => {
                Ok(ConstValue::Bool(a > b))
            }
            (MirBinaryOp::GtEq, ConstValue::Nat(a), ConstValue::Nat(b)) => {
                Ok(ConstValue::Bool(a >= b))
            }
            (MirBinaryOp::AndAnd, ConstValue::Bool(a), ConstValue::Bool(b)) => {
                Ok(ConstValue::Bool(a && b))
            }
            (MirBinaryOp::OrOr, ConstValue::Bool(a), ConstValue::Bool(b)) => {
                Ok(ConstValue::Bool(a || b))
            }
            (MirBinaryOp::BitAnd, ConstValue::Nat(a), ConstValue::Nat(b)) => {
                Ok(ConstValue::Nat(a & b))
            }
            (MirBinaryOp::BitOr, ConstValue::Nat(a), ConstValue::Nat(b)) => {
                Ok(ConstValue::Nat(a | b))
            }
            (MirBinaryOp::BitXor, ConstValue::Nat(a), ConstValue::Nat(b)) => {
                Ok(ConstValue::Nat(a ^ b))
            }
            (MirBinaryOp::Add, ConstValue::Nat(a), ConstValue::Nat(b)) => {
                a.checked_add(b).map(ConstValue::Nat).ok_or_else(|| {
                    self.const_error(ConstEvalError::InvalidConstBinaryExpression, span)
                })
            }
            (MirBinaryOp::Sub, ConstValue::Nat(a), ConstValue::Nat(b)) => {
                Ok(ConstValue::Nat(a.saturating_sub(b)))
            }
            (MirBinaryOp::Mul, ConstValue::Nat(a), ConstValue::Nat(b)) => {
                a.checked_mul(b).map(ConstValue::Nat).ok_or_else(|| {
                    self.const_error(ConstEvalError::InvalidConstBinaryExpression, span)
                })
            }
            (MirBinaryOp::Div, ConstValue::Nat(a), ConstValue::Nat(b)) if b != 0 => {
                Ok(ConstValue::Nat(a / b))
            }
            (MirBinaryOp::Rem, ConstValue::Nat(a), ConstValue::Nat(b)) if b != 0 => {
                Ok(ConstValue::Nat(a % b))
            }
            (MirBinaryOp::Shr | MirBinaryOp::AShr, ConstValue::Nat(a), ConstValue::Nat(b)) => Ok(
                ConstValue::Nat(a.checked_shr(b.min(64) as u32).unwrap_or(0)),
            ),
            (MirBinaryOp::Shl, ConstValue::Nat(a), ConstValue::Nat(b)) => u32::try_from(b)
                .ok()
                .and_then(|n| 1u64.checked_shl(n))
                .and_then(|v| a.checked_mul(v))
                .map(ConstValue::Nat)
                .ok_or_else(|| {
                    self.const_error(ConstEvalError::InvalidConstBinaryExpression, span)
                }),
            _ => Err(self.const_error(ConstEvalError::InvalidConstBinaryExpression, span)),
        }
    }

    fn unknown_binary_value(
        &self,
        op: MirBinaryOp,
        lhs: ConstValue,
        rhs: ConstValue,
        span: Span,
    ) -> Result<ConstValue, CompileError> {
        let lhs_kind = self.kind_of(lhs);
        let rhs_kind = self.kind_of(rhs);
        match op {
            MirBinaryOp::Eq | MirBinaryOp::NotEq => {
                if lhs_kind == rhs_kind {
                    Ok(ConstValue::Unknown(ConstKind::Bool))
                } else {
                    Err(self.const_error(ConstEvalError::ConstEqualityTypeMismatch, span))
                }
            }
            MirBinaryOp::Lt | MirBinaryOp::LtEq | MirBinaryOp::Gt | MirBinaryOp::GtEq => {
                self.require_kind(lhs_kind, ConstKind::Nat, span)?;
                self.require_kind(rhs_kind, ConstKind::Nat, span)?;
                Ok(ConstValue::Unknown(ConstKind::Bool))
            }
            MirBinaryOp::AndAnd | MirBinaryOp::OrOr => {
                self.require_kind(lhs_kind, ConstKind::Bool, span)?;
                self.require_kind(rhs_kind, ConstKind::Bool, span)?;
                Ok(ConstValue::Unknown(ConstKind::Bool))
            }
            MirBinaryOp::Add
            | MirBinaryOp::BitAnd
            | MirBinaryOp::BitOr
            | MirBinaryOp::BitXor
            | MirBinaryOp::Sub
            | MirBinaryOp::Mul
            | MirBinaryOp::Div
            | MirBinaryOp::Rem
            | MirBinaryOp::Shl
            | MirBinaryOp::Shr
            | MirBinaryOp::AShr => {
                self.require_kind(lhs_kind, ConstKind::Nat, span)?;
                self.require_kind(rhs_kind, ConstKind::Nat, span)?;
                Ok(ConstValue::Unknown(ConstKind::Nat))
            }
            _ => Err(self.const_error(ConstEvalError::InvalidConstBinaryExpression, span)),
        }
    }

    fn eval_function(
        &mut self,
        function: &ConstFunction,
        values: BTreeMap<String, ConstValue>,
    ) -> Result<ConstValue, CompileError> {
        if function.is_unsupported() {
            return Err(CompileError::lowering_at(
                ConstEvalError::InvalidElaborationExpression,
                function
                    .unsupported_span()
                    .unwrap_or_else(|| function.span()),
            ));
        }
        self.call_stack.push(function.name().to_string());
        let mut env = ConstEvalEnv::with_owner(Some(function.def()));
        for (name, value) in values {
            env.bind(name, value);
        }
        let block = function.block(function.entry()).ok_or_else(|| {
            CompileError::lowering_at(
                ConstEvalError::InvalidElaborationExpression,
                function.span(),
            )
        })?;
        let _entry_exists = block;
        let result = self.execute_function(function, &mut env);
        self.call_stack.pop();
        result
    }

    fn execute_function(
        &mut self,
        function: &ConstFunction,
        env: &mut ConstEvalEnv,
    ) -> Result<ConstValue, CompileError> {
        let mut current = function.entry();
        loop {
            self.consume_step(function.span())?;
            let block = function.block(current).ok_or_else(|| {
                CompileError::lowering_at(
                    ConstEvalError::InvalidElaborationExpression,
                    function.span(),
                )
            })?;
            for stmt in block.stmts() {
                self.eval_stmt(stmt, env)?;
            }
            match block.terminator() {
                Terminator::Goto(target) => current = *target,
                Terminator::Branch {
                    cond,
                    then_block,
                    else_block,
                } => match self.mir_expr_value(cond, env)? {
                    ConstValue::Bool(true) => current = *then_block,
                    ConstValue::Bool(false) => current = *else_block,
                    ConstValue::Unknown(ConstKind::Bool) => {
                        return Err(CompileError::lowering_at(
                            ConstEvalError::InvalidElaborationExpression,
                            cond.span(),
                        ));
                    }
                    ConstValue::Unknown(ConstKind::Nat)
                    | ConstValue::Nat(_)
                    | ConstValue::Word(_) => {
                        return Err(CompileError::lowering_at(
                            TirError::ElaborationIfRequiresBool,
                            cond.span(),
                        ));
                    }
                    ConstValue::Unknown(ConstKind::Struct(_)) | ConstValue::Struct(_) => {
                        return Err(CompileError::lowering_at(
                            TirError::ElaborationIfRequiresBool,
                            cond.span(),
                        ));
                    }
                },
                Terminator::Return(Some(expr)) => {
                    let expected = self
                        .program_layout
                        .and_then(|p| p.widths.as_ref())
                        .and_then(|w| w.result_domain(function.def()));
                    return self.mir_expr_value_in(expr, env, expected);
                }
                Terminator::Return(None) => {
                    return Err(CompileError::lowering_at(
                        ConstEvalError::InvalidElaborationExpression,
                        function.span(),
                    ));
                }
            }
        }
    }

    fn eval_stmt(&mut self, stmt: &ConstStmt, env: &mut ConstEvalEnv) -> Result<(), CompileError> {
        match stmt {
            ConstStmt::Assign { local, value } => {
                self.consume_step(value.span())?;
                let value = self.mir_expr_value(value, env)?;
                env.bind(local.name(), value);
                Ok(())
            }
        }
    }

    fn mir_expr_value(
        &mut self,
        expr: &ConstExpr,
        env: &mut ConstEvalEnv,
    ) -> Result<ConstValue, CompileError> {
        self.mir_expr_value_in(expr, env, None)
    }

    pub(crate) fn mir_expr_value_in(
        &mut self,
        expr: &ConstExpr,
        env: &mut ConstEvalEnv,
        expected: Option<crate::tir::ScalarDomain>,
    ) -> Result<ConstValue, CompileError> {
        self.consume_step(expr.span())?;
        if let Some(value) = self.word_value(expr, env, expected)? {
            if let Some(origin) = expr.origin() {
                self.expr_values.insert(origin, value.clone());
            }
            return Ok(value);
        }
        let value = match expr.kind() {
            ConstExprKind::Local(local) => self
                .local_words
                .and_then(|lookup| lookup(local.id()?))
                .or_else(|| env.value(local.name()))
                .ok_or_else(|| {
                    CompileError::lowering_at(
                        ConstEvalError::UnknownElaborationIdentifier {
                            name: local.name().to_string(),
                        },
                        expr.span(),
                    )
                }),
            ConstExprKind::Unknown(kind) => Ok(ConstValue::Unknown(*kind)),
            ConstExprKind::Word(value) => Ok(ConstValue::Word(value.clone())),
            ConstExprKind::Integer(_) => {
                Err(self.const_error(ConstEvalError::InvalidElaborationExpression, expr.span()))
            }
            ConstExprKind::Conversion { op, width, value } => {
                self.convert_word((*op, *width), value, expr.span(), env)
            }
            ConstExprKind::Nat(value) => Ok(ConstValue::Nat(*value)),
            ConstExprKind::Bool(value) => Ok(ConstValue::Bool(*value)),
            ConstExprKind::Aggregate { kind, fields } => {
                Ok(ConstValue::Struct(ConstStructValue::new(
                    *kind,
                    fields
                        .iter()
                        .map(|field| {
                            self.mir_expr_value(field.value(), env).map(|value| {
                                ConstStructFieldValue::new(field.name().to_string(), value)
                            })
                        })
                        .collect::<Result<Vec<_>, _>>()?,
                )))
            }
            ConstExprKind::Field { base, field } => {
                let base_value = self.mir_expr_value(base, env)?;
                self.field_value(base_value, field, expr.span())
            }
            ConstExprKind::Unary { op, expr: inner } => {
                let value = self.mir_expr_value(inner, env)?;
                match (*op, value) {
                    (MirUnaryOp::Neg, ConstValue::Nat(0)) => Ok(ConstValue::Nat(0)),
                    (MirUnaryOp::Not | MirUnaryOp::NotWord, ConstValue::Bool(value)) => {
                        Ok(ConstValue::Bool(!value))
                    }
                    (
                        MirUnaryOp::Not | MirUnaryOp::NotWord,
                        ConstValue::Unknown(ConstKind::Bool),
                    ) => Ok(ConstValue::Unknown(ConstKind::Bool)),
                    _ => Err(CompileError::lowering_at(
                        ConstEvalError::InvalidConstUnaryExpression,
                        expr.span(),
                    )),
                }
            }
            ConstExprKind::Binary { op, left, right } => {
                let lhs = self.mir_expr_value(left, env)?;
                // Short-circuit &&: LHS = false
                if *op == MirBinaryOp::AndAnd && matches!(lhs, ConstValue::Bool(false)) {
                    if let Some(origin) = expr.origin() {
                        self.expr_values.insert(origin, lhs.clone());
                    }
                    return Ok(lhs);
                }
                // Short-circuit ||: LHS = true
                if *op == MirBinaryOp::OrOr && matches!(lhs, ConstValue::Bool(true)) {
                    if let Some(origin) = expr.origin() {
                        self.expr_values.insert(origin, lhs.clone());
                    }
                    return Ok(lhs);
                }
                let rhs = self.mir_expr_value(right, env)?;
                self.binary_result(*op, lhs, rhs, expr.span())
            }
            ConstExprKind::Math { op, args } => {
                let boolean = *op == syl_hir::math::NatBuiltin::IsPow2;
                let mut values = Vec::new();
                for arg in args {
                    match self.mir_expr_value(arg, env)? {
                        ConstValue::Nat(v) => values.push(v),
                        ConstValue::Unknown(ConstKind::Nat) => {
                            return Ok(ConstValue::Unknown(if boolean {
                                ConstKind::Bool
                            } else {
                                ConstKind::Nat
                            }));
                        }
                        _ => {
                            return Err(self.const_error(
                                ConstEvalError::InvalidElaborationExpression,
                                expr.span(),
                            ));
                        }
                    }
                }
                let n = op.evaluate(&values).ok_or_else(|| {
                    self.const_error(ConstEvalError::InvalidElaborationExpression, expr.span())
                })?;
                Ok(if boolean {
                    ConstValue::Bool(n != 0)
                } else {
                    ConstValue::Nat(n)
                })
            }
            ConstExprKind::Call { callee, args } => {
                let Some(function) = self.program.function(*callee) else {
                    let name = format!("def#{}", callee.get());
                    return Err(CompileError::lowering_at(
                        ConstEvalError::UnknownElaborationIdentifier { name },
                        expr.span(),
                    ));
                };
                let mut values = BTreeMap::new();
                let mut arg_values = Vec::new();
                for (index, (param, arg)) in function.params().iter().zip(args).enumerate() {
                    let expected = self
                        .program_layout
                        .and_then(|p| p.widths.as_ref())
                        .and_then(|w| w.parameter_domain(*callee, index));
                    let value = self.mir_expr_value_in(arg, env, expected)?;
                    arg_values.push(value.clone());
                    values.insert(param.clone(), value);
                }
                if values
                    .values()
                    .any(|value| matches!(value, ConstValue::Unknown(_)))
                {
                    function.ret_kind().map(ConstValue::Unknown).ok_or_else(|| {
                        CompileError::lowering_at(
                            ConstEvalError::InvalidElaborationExpression,
                            expr.span(),
                        )
                    })
                } else {
                    let cache_key = ConstCallKey {
                        callee: *callee,
                        args: arg_values,
                    };
                    if let Some(value) = self.call_cache.get(&cache_key).cloned() {
                        Ok(value)
                    } else {
                        let value = self.eval_function(function, values)?;
                        self.call_cache.insert(cache_key, value.clone());
                        Ok(value)
                    }
                }
            }
            ConstExprKind::Unsupported => {
                return Err(CompileError::lowering_at(
                    ConstEvalError::InvalidElaborationExpression,
                    expr.span(),
                ));
            }
        }?;
        let value = self.materialize_word(value, expr, expected)?;
        if let Some(origin) = expr.origin() {
            self.expr_values.insert(origin, value.clone());
        }
        Ok(value)
    }

    fn consume_step(&mut self, span: Span) -> Result<(), CompileError> {
        if self.remaining_steps == 0 || self.step_check.is_some_and(|check| !check(span)) {
            return Err(CompileError::lowering_at(
                ConstEvalError::StepLimitExceeded {
                    limit: self.step_limit,
                },
                span,
            ));
        }
        self.remaining_steps -= 1;
        Ok(())
    }

    fn kind_of(&self, value: ConstValue) -> ConstKind {
        match value {
            ConstValue::Bool(_) => ConstKind::Bool,
            ConstValue::Nat(_) | ConstValue::Word(_) => ConstKind::Nat,
            ConstValue::Struct(value) => ConstKind::Struct(value.kind()),
            ConstValue::Unknown(kind) => kind,
        }
    }

    fn field_value(
        &self,
        base: ConstValue,
        field: &str,
        span: Span,
    ) -> Result<ConstValue, CompileError> {
        match base {
            ConstValue::Struct(value) => value
                .field_value(field)
                .cloned()
                .ok_or_else(|| self.unknown_field_error(value.kind(), field, span)),
            ConstValue::Unknown(ConstKind::Struct(kind)) => self
                .program_layout
                .and_then(|program| program.field_kind(kind, field))
                .map(ConstValue::Unknown)
                .ok_or_else(|| self.unknown_field_error(kind, field, span)),
            ConstValue::Unknown(ConstKind::Nat)
            | ConstValue::Unknown(ConstKind::Bool)
            | ConstValue::Nat(_)
            | ConstValue::Word(_)
            | ConstValue::Bool(_) => Err(CompileError::lowering_at(
                ConstEvalError::InvalidElaborationExpression,
                span,
            )),
        }
    }

    fn unknown_field_error(&self, kind: ConstStructKind, field: &str, span: Span) -> CompileError {
        let ty = self
            .program_layout
            .and_then(|program| program.struct_def(kind.def()))
            .map(|def| def.name().to_string())
            .unwrap_or_else(|| format!("def#{}", kind.def().get()));
        CompileError::lowering_at(
            TirError::UnknownAggregateField {
                ty,
                field: field.to_string(),
            },
            span,
        )
    }

    fn require_kind(
        &self,
        actual: ConstKind,
        expected: ConstKind,
        span: Span,
    ) -> Result<(), CompileError> {
        if actual == expected {
            Ok(())
        } else {
            Err(self.const_error(ConstEvalError::ConstComparisonTypeMismatch, span))
        }
    }

    fn const_error(&self, kind: impl Into<LoweringError>, span: Span) -> CompileError {
        CompileError::lowering_at(kind, span)
    }
}

#[cfg(test)]
mod tests;
