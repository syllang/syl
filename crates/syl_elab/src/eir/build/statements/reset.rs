use super::{EirBuilder, Env};
use crate::{
    CompileError, EirError,
    eir::{EirExpr, EirPortDomain, EirReset, EirResetMode, EirResetPolarity},
    mir::MirTypeRef,
    program::{ElabBlock, ElabExpr, ElabExprNode, ElabRegReset, ElabStmt},
};
use syl_hir::{HirResetMode, HirResetPolarity};
use syl_span::Span;

impl<C: crate::const_eval::ConstValueElaborator + ?Sized> EirBuilder<'_, C> {
    pub(super) fn index_controls(&self, body: &ElabBlock, env: &mut Env) {
        // Hardware wires are concurrent. Resolve control aliases even when their
        // declaration or continuous drive follows the sampling statement.
        for stmt in &body.stmts {
            if let ElabStmt::Signal {
                name, ty: Some(ty), ..
            } = stmt
            {
                let ty = self.subst_type_vars(ty, &env.type_replacements);
                if matches!(ty.type_name(), Some("Clock" | "Reset")) && env.var(name).is_none() {
                    env.insert(name, EirExpr::ident(env.local_name(name)), ty);
                }
            }
        }
        // Let bindings are lexical. Keep their wire sources local to the
        // prepass so later bindings never leak into ordinary expression lowering.
        let mut lets = std::collections::HashMap::new();
        for stmt in &body.stmts {
            let (name, value) = match stmt {
                ElabStmt::Let {
                    name,
                    value: Some(value),
                    ..
                }
                | ElabStmt::Signal {
                    name,
                    value: Some(value),
                    ..
                } => (name.as_str(), value),
                ElabStmt::Drive { target, value, .. } => {
                    let Some(name) = target.wire_name() else {
                        continue;
                    };
                    (name, value)
                }
                _ => continue,
            };
            let source = value
                .wire_name()
                .and_then(|name| lets.get(name).copied().unwrap_or(Some(name)));
            if matches!(stmt, ElabStmt::Let { .. }) {
                lets.insert(name, source);
            } else if let Some(source) = source {
                env.record_control_alias(name, source, self);
            }
        }
    }

    pub(in crate::eir::build) fn reset_domain<'b>(
        &self,
        ty: &'b MirTypeRef,
    ) -> Option<&'b MirTypeRef> {
        self.first_type_arg(ty).filter(|a| {
            !matches!(
                a.path_name(),
                Some("Sync" | "Async" | "ActiveHigh" | "ActiveLow")
            )
        })
    }

    pub(in crate::eir::build) fn port_domain(&self, ty: &MirTypeRef) -> EirPortDomain {
        match self.static_type_name(ty) {
            Some("Clock") => EirPortDomain::Clock {
                domain: self
                    .first_type_arg(ty)
                    .and_then(MirTypeRef::path_name)
                    .map(str::to_owned),
            },
            Some("Reset") => EirPortDomain::Reset {
                mode: Self::reset_config(Some(ty)).0,
                polarity: Self::reset_config(Some(ty)).1,
                domain: self
                    .reset_domain(ty)
                    .and_then(MirTypeRef::path_name)
                    .map(str::to_owned),
            },
            _ => EirPortDomain::Data,
        }
    }

    fn reset_var<'b>(&self, expr: &ElabExpr, env: &'b Env) -> Option<&'b super::super::VarInfo> {
        match &expr.node {
            ElabExprNode::Ident(name) => env.var(name),
            ElabExprNode::Group(inner) => self.reset_var(inner, env),
            _ => {
                let code = self.elab_expr(expr, env);
                env.vars
                    .values()
                    .find(|v| v.code == code && self.static_type_name(&v.ty) == Some("Reset"))
            }
        }
    }

    pub(super) fn register_clock_reset(
        &self,
        reset: Option<&ElabRegReset>,
        span: Span,
        env: &Env,
        reads: &mut Vec<EirExpr>,
    ) -> Result<(EirExpr, Option<EirReset>), CompileError> {
        let var = reset.and_then(|r| match &r.domain {
            Some(domain) => self.reset_var(domain, env),
            None => {
                let implicit = env.single_by_type("Reset")?;
                env.vars
                    .values()
                    .find(|v| v.code == implicit && self.static_type_name(&v.ty) == Some("Reset"))
            }
        });
        // An explicit reset synchronizer is the one place where assertion
        // can originate in another domain. The DRC must prove its release
        // chain before accepting any such destination-clock storage.
        let matching = var.and_then(|v| env.clock_for_reset(v, self)).or_else(|| {
            let source = var?;
            if Self::reset_config(Some(&source.ty)).0 != EirResetMode::Async {
                return None;
            }
            let crate::program::ElabCallable::Cell(cell) =
                self.program.callable_by_def(env.owner?)?
            else {
                return None;
            };
            let crossing = cell.cdc_crossings.iter().find(|c| {
                c.input_port() == source.code.fact_key()
                    && env
                        .var(c.output_port())
                        .is_some_and(|o| self.static_type_name(&o.ty) == Some("Reset"))
            })?;
            Some(env.var(crossing.dst_clock())?.code.clone())
        });
        let fallback = env.single_by_type("Clock");
        if matching.is_none()
            && let Some(var) = var
            && let Some(domain) = self.reset_domain(&var.ty)
            && let Some(clock) = fallback.as_ref()
        {
            let clock_var = env
                .vars
                .values()
                .find(|v| v.code == *clock && self.static_type_name(&v.ty) == Some("Clock"));
            let clock_domain = clock_var
                .and_then(|v| self.first_type_arg(&v.ty))
                .and_then(MirTypeRef::path_name)
                .unwrap_or("<unspecified>");
            return Err(CompileError::lowering_at(
                EirError::ResetClockDomainMismatch {
                    reset: var.code.fact_key(),
                    reset_domain: domain.path_name().unwrap_or("<unknown>").into(),
                    clock: clock.fact_key(),
                    clock_domain: clock_domain.into(),
                },
                span,
            ));
        }
        let clock = matching
            .or(fallback)
            .ok_or_else(|| CompileError::lowering_at(EirError::RegisterRequiresClock, span))?;
        let Some(reset) = reset else {
            return Ok((clock, None));
        };
        let condition = reset
            .domain
            .as_ref()
            .map(|e| self.elab_expr(e, env))
            .or_else(|| env.single_by_type("Reset"))
            .ok_or_else(|| {
                CompileError::lowering_at(EirError::RegisterRequiresReset, reset.span)
            })?;
        let (mode, polarity) = self.reset_config_for_code(&condition, env);
        let conflict = reset
            .mode
            .is_some_and(|m| matches!(m, HirResetMode::Async) != (mode == EirResetMode::Async))
            || reset.polarity.is_some_and(|p| {
                matches!(p, HirResetPolarity::ActiveLow)
                    != (polarity == EirResetPolarity::ActiveLow)
            });
        if conflict {
            return Err(CompileError::lowering_at(
                EirError::ResetConfigConflict {
                    name: condition.fact_key(),
                    detail: "register qualifiers disagree with the Reset type".into(),
                },
                reset.span,
            ));
        }
        reads.extend(self.elab_read_places(&reset.value, env));
        Ok((
            clock,
            Some(
                EirReset::new(condition, self.elab_expr(&reset.value, env))
                    .with_mode(mode)
                    .with_polarity(polarity),
            ),
        ))
    }

    pub(super) fn reset_config_for_code(
        &self,
        condition: &EirExpr,
        env: &Env,
    ) -> (EirResetMode, EirResetPolarity) {
        let ty = env
            .vars
            .values()
            .find(|v| v.code == *condition && self.static_type_name(&v.ty) == Some("Reset"))
            .map(|v| &v.ty);
        Self::reset_config(ty)
    }

    fn reset_config(ty: Option<&MirTypeRef>) -> (EirResetMode, EirResetPolarity) {
        let args = ty.and_then(MirTypeRef::args).unwrap_or_default();
        (
            if args.iter().any(|a| a.path_name() == Some("Async")) {
                EirResetMode::Async
            } else {
                EirResetMode::Sync
            },
            if args.iter().any(|a| a.path_name() == Some("ActiveLow")) {
                EirResetPolarity::ActiveLow
            } else {
                EirResetPolarity::ActiveHigh
            },
        )
    }
}
