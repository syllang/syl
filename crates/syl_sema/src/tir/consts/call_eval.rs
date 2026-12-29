use super::{TirConstEnv, TirConstKind, TirConstStructValue, TirConstValue};
use crate::{
    ActualFormalBinder, CompileError, ConstEvalError, LoweringError,
    hir::{HirBodyExpr, HirExprNode},
    ir::const_mir::{
        ConstEvalEnv, ConstMirBuilder, ConstMirProgram, ConstStructFieldValue, ConstStructValue,
        ConstValue,
    },
    tir::{TypePhaseChecker, design::TirDesignBuilder},
};
use std::collections::BTreeMap;

fn is_word_failure(error: &CompileError) -> bool {
    matches!(
        error.kind(),
        LoweringError::Const(ConstEvalError::WordLimitExceeded { .. })
    )
}

impl TirConstEnv {
    pub(super) fn word_value(
        &self,
        expr: &HirBodyExpr,
        checker: &TypePhaseChecker,
    ) -> Result<Option<TirConstValue>, CompileError> {
        // Forwarding a local word needs no new copy of the const program.
        let mut value = expr;
        while let HirExprNode::Group(inner) = &value.node {
            value = inner;
        }
        if let Some(syl_hir::resolution::HirResolution::Local(id)) =
            checker.hir.expr_resolutions().get(&value.id())
            && let Some(bits) = self.words.get(id)
        {
            return Ok(Some(bits.clone()));
        }
        // Standalone operands of a static guard may have no contextual
        // declaration. Use the inferred hardware type in that case.
        let domain = crate::tir::ScalarDomain::of(&checker.infer_expr_type(self.owner, expr));
        match self.evaluate_mir_in(expr, checker, domain) {
            Ok(Some(value @ (TirConstValue::Nat(_) | TirConstValue::Word(_)))) => Ok(Some(value)),
            Err(error) if is_word_failure(&error) => Err(error),
            _ => Ok(None),
        }
    }

    pub(in crate::tir) fn const_mir_value(
        &self,
        expr: &HirBodyExpr,
        checker: &TypePhaseChecker,
    ) -> Option<TirConstValue> {
        self.evaluate_mir(expr, checker).ok().flatten()
    }

    // A symbolic call can be deferred. A known invalid operation in a
    // function body must not fall through to the hardware emitter as a call.
    pub(in crate::tir) fn check_natural_call(
        &self,
        expr: &HirBodyExpr,
        checker: &TypePhaseChecker,
    ) -> Result<(), CompileError> {
        if let HirExprNode::Call { callee, args } = &expr.node
            && let Some(function) = self.fn_item(callee, checker)
            && self.expr_kind(expr, checker) == Some(TirConstKind::Nat)
            && let Err(error) = self.evaluate_mir(expr, checker)
            && matches!(
                error.kind(),
                LoweringError::Const(
                    ConstEvalError::InvalidConstUnaryExpression
                        | ConstEvalError::InvalidConstBinaryExpression
                )
            )
        {
            // A bad actual is diagnosed on its own span by the binder.
            // Only attribute failures with concrete inputs to the call.
            let actuals = args
                .iter()
                .map(|arg| (arg.name.as_deref(), arg.value.span(), &arg.value));
            let Ok(Some(ordered)) =
                ActualFormalBinder::new(&function.params).bind_in_order(&function.name, actuals)
            else {
                return Ok(());
            };
            for (arg, param) in ordered.into_iter().zip(&function.params) {
                let value = match checker.mir_type_kind(&param.ty) {
                    Some(kind) => self.value_for_kind(kind, arg, checker),
                    None => self.struct_value_for_expr(arg, checker),
                };
                if value.is_none() {
                    return Ok(());
                }
            }
            return Err(CompileError::lowering_with_related(
                error.kind().clone(),
                expr.span(),
                [(
                    error.diagnostic().span,
                    "this operation cannot produce a 64-bit nat for these arguments".into(),
                )],
            ));
        }
        Ok(())
    }

    fn evaluate_mir(
        &self,
        expr: &HirBodyExpr,
        checker: &TypePhaseChecker,
    ) -> Result<Option<TirConstValue>, CompileError> {
        self.evaluate_mir_in(expr, checker, None)
    }

    // The width bound applies to materialized values, not runtime ports.
    pub(in crate::tir) fn check_wide_argument(
        &self,
        expr: &HirBodyExpr,
        checker: &TypePhaseChecker,
        width: u64,
        signed: bool,
    ) -> Result<(), CompileError> {
        // Literal bounds were checked by the type checker. Forwarding a
        // declaration or a checked literal cannot add arithmetic work.
        let mut value = expr;
        while let HirExprNode::Group(inner) = &value.node {
            value = inner;
        }
        if width <= crate::ir::const_mir::MAX_WORD_BITS
            && matches!(value.node, HirExprNode::Int(_) | HirExprNode::Ident(_))
        {
            return Ok(());
        }
        let domain = crate::tir::ScalarDomain::Word {
            width: Some(width),
            signed,
        };
        if let Err(error) = self.evaluate_mir_in(expr, checker, Some(domain))
            && is_word_failure(&error)
        {
            return Err(error);
        }
        Ok(())
    }

    fn evaluate_mir_in(
        &self,
        expr: &HirBodyExpr,
        checker: &TypePhaseChecker,
        domain: Option<crate::tir::ScalarDomain>,
    ) -> Result<Option<TirConstValue>, CompileError> {
        let tir = TirDesignBuilder::default()
            .hir(checker.hir.clone())
            .active_widths(checker.active_widths.borrow().clone())
            .type_table(checker.type_table.clone())
            .enum_variant_values(checker.enum_variant_values.clone())
            .expr_phases(checker.expr_phases.clone())
            .expr_types(checker.expr_types.clone())
            .binding_kinds(checker.binding_kinds.clone())
            .binding_types(checker.binding_types.clone())
            .build();
        let lowering = ConstMirBuilder::new(&tir);
        let program = lowering.build()?;
        let mut env = ConstEvalEnv::with_owner(Some(self.owner));
        for (id, binding) in &self.bindings {
            let Some(value) = binding
                .value
                .as_ref()
                .and_then(|value| value.to_const(&program))
            else {
                continue;
            };
            let Some(local) = checker.hir.local(*id) else {
                return Ok(None);
            };
            env.bind(local.name.clone(), value);
        }
        // A block can contain many immutable words. Borrow only those read by
        // this initializer, using the same resolved locals for guards and values.
        let word = |id| self.words.get(&id)?.to_const(&program);
        let evaluator = || program.evaluator().with_local_words(&word);
        let lowered = lowering.lower_const_expr_in(self.owner, expr, &env, evaluator);
        Ok(TirConstValue::from_const(
            evaluator().mir_expr_value_in(&lowered, &mut env, domain)?,
        ))
    }
}

impl TirConstValue {
    fn from_const(value: ConstValue) -> Option<Self> {
        match value {
            ConstValue::Nat(value) => Some(Self::Nat(value)),
            ConstValue::Word(value) => Some(Self::Word(value)),
            ConstValue::Bool(value) => Some(Self::Bool(value)),
            ConstValue::Struct(value) => Some(Self::Struct(TirConstStructValue {
                def: value.kind().def(),
                fields: value
                    .fields()
                    .iter()
                    .map(|field| {
                        Some((
                            field.name().to_string(),
                            Self::from_const(field.value().clone())?,
                        ))
                    })
                    .collect::<Option<BTreeMap<_, _>>>()?,
            })),
            ConstValue::Unknown(_) => None,
        }
    }

    fn to_const(&self, program: &ConstMirProgram) -> Option<ConstValue> {
        match self {
            Self::Nat(value) => Some(ConstValue::Nat(*value)),
            Self::Word(value) => Some(ConstValue::Word(value.clone())),
            Self::Bool(value) => Some(ConstValue::Bool(*value)),
            Self::Struct(value) => Some(ConstValue::Struct(ConstStructValue::new(
                program.struct_kind(value.def)?,
                value
                    .fields
                    .iter()
                    .map(|(name, value)| {
                        Some(ConstStructFieldValue::new(
                            name.clone(),
                            value.to_const(program)?,
                        ))
                    })
                    .collect::<Option<Vec<_>>>()?,
            ))),
        }
    }
}
