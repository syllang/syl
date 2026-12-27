//! Check instantiated bodies in private type tables. The owner's canonical
//! TIR and its elaboration cache always represent the parametric declaration.

use super::{TirConstTerm, TirGenericArg, TirType, TirTypeTable, TypePhaseChecker};
use crate::{CompileError, ConstEvalError, LoweringError, TirError, ir::const_mir::STEP_LIMIT};
use std::collections::{BTreeMap, BTreeSet};
use syl_hir::{DefId, LocalId};
use syl_span::{DiagnosticRelatedInfo, Span};

pub(super) struct Specialization {
    def: DefId,
    site: Span,
    nats: BTreeMap<LocalId, u64>,
    bools: BTreeMap<LocalId, bool>,
    types: BTreeMap<LocalId, TirType>,
}

impl Specialization {
    // Count the expanded type arguments as well as the calls. A changing
    // type such as [2]T can otherwise grow without repeating a key.
    fn consume_budget(&self, remaining: &mut usize) -> Result<(), CompileError> {
        let exhausted = || {
            CompileError::lowering_at(
                ConstEvalError::StepLimitExceeded { limit: STEP_LIMIT },
                self.site,
            )
        };
        *remaining = remaining.checked_sub(1).ok_or_else(exhausted)?;
        let mut types: Vec<_> = self.types.values().collect();
        while let Some(ty) = types.pop() {
            *remaining = remaining.checked_sub(1).ok_or_else(exhausted)?;
            match ty {
                TirType::Array { elem, .. } | TirType::View { base: elem, .. } => types.push(elem),
                TirType::Clock {
                    domain: Some(domain),
                }
                | TirType::Reset {
                    domain: Some(domain),
                    ..
                } => types.push(domain),
                TirType::Named { args, .. } => {
                    for arg in args {
                        if let TirGenericArg::Type(ty) = arg {
                            types.push(ty);
                        }
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }
}

impl TypePhaseChecker {
    pub(super) fn check_specialization(
        &mut self,
        def: DefId,
        site: Span,
        bindings: &BTreeMap<LocalId, TirGenericArg>,
    ) -> Result<(), CompileError> {
        if bindings.is_empty() {
            return Ok(());
        }
        let mut call = Specialization {
            def,
            site,
            nats: BTreeMap::new(),
            bools: BTreeMap::new(),
            types: BTreeMap::new(),
        };
        // Resolve names in the caller before scheduling work in the callee.
        for (id, arg) in bindings {
            match arg {
                TirGenericArg::Const(term) => match self.evaluated_const_term(term) {
                    TirConstTerm::NatLiteral(n) => {
                        call.nats.insert(*id, n);
                    }
                    TirConstTerm::BoolLiteral(b) => {
                        call.bools.insert(*id, b);
                    }
                    _ => {}
                },
                TirGenericArg::Type(ty)
                    if self.hir.local(*id).is_some_and(|local| {
                        self.generic_kind(def, &local.name) == Some("type")
                    }) =>
                {
                    call.types.insert(*id, *ty.clone());
                }
                _ => {}
            }
        }
        if call.nats.is_empty() && call.bools.is_empty() && call.types.is_empty() {
            return Ok(());
        }
        if let Some(pending) = &mut self.pending_specializations {
            pending.push(call);
            return Ok(());
        }
        self.check_instantiations(vec![call])
    }

    // A decreasing parameter can revisit the same definition many times.
    // Deduplicate by actual arguments, and use a worklist to keep recursive
    // designs off the compiler call stack.
    pub(super) fn check_instantiations(
        &self,
        calls: Vec<Specialization>,
    ) -> Result<(), CompileError> {
        let mut pending = calls
            .into_iter()
            .rev()
            .map(|call| (call, Vec::new()))
            .collect::<Vec<_>>();
        let mut seen = BTreeSet::new();
        let mut types = TirTypeTable::new();
        let mut first_error = None;
        let mut remaining = STEP_LIMIT;
        while let Some((call, mut path)) = pending.pop() {
            let def = call.def;
            let type_ids = call
                .types
                .iter()
                .map(|(id, ty)| (*id, types.intern(ty.clone())))
                .collect::<Vec<_>>();
            if !seen.insert((def, call.nats.clone(), call.bools.clone(), type_ids)) {
                continue;
            }
            call.consume_budget(&mut remaining)?;
            if !path.contains(&(def, call.site)) {
                path.push((def, call.site));
            }

            let mut child = Self::new(self.hir.clone());
            child.current_owner = Some(def);
            child.remaining_iterations = remaining;
            child.pending_specializations = Some(Vec::new());
            child.local_nats = call.nats;
            child.local_bools = call.bools;
            child.specialized_types = call.types;
            let mut errors = Vec::new();
            let result = if let Some(map) = self.hir.maps().get(&def) {
                child.check_map(def, map, &mut errors)
            } else if let Some(cell) = self.hir.callables().get(&def) {
                child.check_callable(def, cell, &mut errors)
            } else {
                continue;
            };
            remaining = child.remaining_iterations;
            if let Err(error) = result {
                errors.push(error);
            }
            // Prefer the author's explanation over any cascading width error.
            for mut error in errors {
                if matches!(
                    error.kind(),
                    LoweringError::Tir(TirError::CompileTimeFailure { .. })
                ) {
                    let CompileError::Lowering { diagnostic, .. } = &mut error;
                    for (target, site) in path {
                        let name = self.hir.def_name(target).unwrap_or("<call>");
                        diagnostic.related.push(DiagnosticRelatedInfo::new(
                            site,
                            format!("instantiated {name} here"),
                        ));
                    }
                    return Err(error);
                }
                first_error.get_or_insert(error);
            }
            for nested in child.pending_specializations.into_iter().flatten().rev() {
                pending.push((nested, path.clone()));
            }
        }
        first_error.map_or(Ok(()), Err)
    }
}
