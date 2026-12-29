//! Validate a use of a layout without replacing open terms by their defaults.
use super::{TirConstTerm as Term, TirType as Ty, TypePhaseChecker};
use crate::{CompileError, TirError};
use syl_span::Span;

impl TypePhaseChecker {
    fn known_dimension(&self, term: &Term) -> Term {
        if matches!(term, Term::Named { .. })
            && let Some(n) = self.term_value(term)
        {
            return Term::NatLiteral(n);
        }
        term.map_operands(|arg| self.known_dimension(arg))
    }

    fn dimension_value(
        &self,
        term: &Term,
        kind: &str,
        span: Span,
    ) -> Result<Option<u64>, CompileError> {
        let known = self.known_dimension(term);
        if known.invalid_dimension()
            || matches!(known, Term::NatLiteral(n) if n == 0 || n > u64::from(u32::MAX))
        {
            return Err(CompileError::lowering_at(
                TirError::TypeMismatch {
                    expected: format!("positive natural {kind}"),
                    actual: known.label(),
                },
                span,
            ));
        }
        Ok(if let Term::NatLiteral(n) = known {
            Some(n)
        } else {
            None
        })
    }

    // A concrete outer argument can make a formerly symbolic field invalid.
    // Check every component, even when another field still has unknown size.
    pub(super) fn check_dimensions(
        &self,
        ty: &Ty,
        span: Span,
    ) -> Result<Option<u64>, CompileError> {
        let size = match ty {
            Ty::Bit => Some(1),
            Ty::UInt { width } | Ty::SInt { width } | Ty::Bits { width } => {
                return self.dimension_value(width, "bit width", span);
            }
            Ty::Array { len, elem } => {
                let count = self.dimension_value(len, "array length", span)?;
                let bits = self.check_dimensions(elem, span)?;
                count.zip(bits).map(|(a, b)| a * b)
            }
            Ty::View { base, .. } => self.check_dimensions(base, span)?,
            Ty::Named {
                def: Some(def),
                args,
                ..
            } => {
                let bundle = self.hir.bundles().get(def);
                let Some(fields) = bundle
                    .map(|item| &item.fields)
                    .or_else(|| self.hir.interfaces().get(def).map(|item| &item.fields))
                else {
                    return Ok(None);
                };
                // Declaration recursion has its own diagnostic. Avoid traversing
                // the same owner again while resolving a recursive field.
                if !self.active_widths.borrow_mut().insert(*def) {
                    return Ok(None);
                }
                let bindings = self
                    .signature_generics(*def)
                    .iter()
                    .zip(args)
                    .filter_map(|(formal, value)| Some((formal.id?, value.clone())))
                    .collect();
                let result = fields.iter().try_fold(Some(0u64), |sum, field| {
                    let ty = self.decoded_type(*def, &field.ty)?.substitute(&bindings);
                    let bits = self.check_dimensions(&ty, span)?;
                    Ok::<_, CompileError>(sum.zip(bits).map(|(a, b)| a.saturating_add(b)))
                });
                self.active_widths.borrow_mut().remove(def);
                let width = result?;
                if bundle.is_none() || fields.is_empty() {
                    return Ok(None);
                }
                width
            }
            _ => None,
        };
        if let Some(n) = size
            && n > u64::from(u32::MAX)
        {
            return Err(CompileError::lowering_at(
                TirError::TypeMismatch {
                    expected: "representable packed bit width".into(),
                    actual: n.to_string(),
                },
                span,
            ));
        }
        Ok(size)
    }
}
