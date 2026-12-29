use crate::{CompileError, EirError, TirError, hir::HirSignatureParam, ir::mir::MirTypeRef};
use std::collections::BTreeMap;
use syl_span::Span;

pub trait FormalBinding {
    fn binding_name(&self) -> &str;
}

impl FormalBinding for HirSignatureParam {
    fn binding_name(&self) -> &str {
        &self.name
    }
}

impl FormalBinding for String {
    fn binding_name(&self) -> &str {
        self
    }
}

impl FormalBinding for (String, MirTypeRef) {
    fn binding_name(&self) -> &str {
        &self.0
    }
}

pub struct ActualFormalBinder<'a, F: FormalBinding> {
    formals: &'a [F],
    formals_by_name: BTreeMap<&'a str, usize>,
    used: Vec<bool>,
    next_positional: usize,
}

impl<'a, F: FormalBinding> ActualFormalBinder<'a, F> {
    pub fn new(formals: &'a [F]) -> Self {
        let mut formals_by_name = BTreeMap::new();
        for (idx, formal) in formals.iter().enumerate() {
            formals_by_name.entry(formal.binding_name()).or_insert(idx);
        }
        Self {
            formals,
            formals_by_name,
            used: vec![false; formals.len()],
            next_positional: 0,
        }
    }

    /// Return the values in formal order, or None if a parameter is missing.
    /// Never compress holes into a shorter positional argument list.
    pub fn bind_in_order<'arg, T>(
        mut self,
        callable_name: &str,
        args: impl IntoIterator<Item = (Option<&'arg str>, Span, T)>,
    ) -> Result<Option<Vec<T>>, CompileError> {
        let mut values: Vec<_> = self.formals.iter().map(|_| None).collect();
        for (name, span, value) in args {
            let index = self.resolve_index(callable_name, name, span)?;
            values[index] = Some(value);
        }
        Ok(values.into_iter().collect())
    }

    pub fn resolve(
        &mut self,
        callable_name: &str,
        arg_name: Option<&str>,
        arg_span: Span,
    ) -> Result<&'a F, CompileError> {
        let index = self.resolve_index(callable_name, arg_name, arg_span)?;
        Ok(&self.formals[index])
    }

    fn resolve_index(
        &mut self,
        callable_name: &str,
        arg_name: Option<&str>,
        arg_span: Span,
    ) -> Result<usize, CompileError> {
        let index = if let Some(name) = arg_name {
            self.formals_by_name.get(name).copied().ok_or_else(|| {
                CompileError::lowering_at(
                    EirError::UnknownParameter {
                        name: name.to_string(),
                        callable: callable_name.to_string(),
                    },
                    arg_span,
                )
            })?
        } else {
            while self.next_positional < self.formals.len() && self.used[self.next_positional] {
                self.next_positional += 1;
            }
            if self.next_positional == self.formals.len() {
                return Err(CompileError::lowering_at(
                    EirError::TooManyPositionalArguments {
                        callable: callable_name.to_string(),
                    },
                    arg_span,
                ));
            }
            let index = self.next_positional;
            self.next_positional += 1;
            index
        };

        if self.used[index] {
            let name = self.formals[index].binding_name().to_string();
            return Err(CompileError::lowering_at(
                EirError::DuplicateArgument { name },
                arg_span,
            ));
        }

        self.used[index] = true;
        Ok(index)
    }

    pub fn is_used(&self, name: &str) -> bool {
        self.formals_by_name
            .get(name)
            .copied()
            .is_some_and(|idx| self.used[idx])
    }
}

impl ActualFormalBinder<'_, HirSignatureParam> {
    /// Check a function or map after binding its receiver and explicit arguments.
    pub(crate) fn missing_arguments<'a>(
        &'a self,
        callable: &'a str,
        call: Span,
    ) -> impl Iterator<Item = CompileError> + 'a {
        self.formals
            .iter()
            .zip(&self.used)
            .filter_map(|(param, used)| (!used).then_some(param))
            .map(move |param| {
                CompileError::lowering_with_related(
                    TirError::MissingArgument {
                        callable: callable.to_owned(),
                        name: param.name.clone(),
                    },
                    call,
                    [(
                        param.span,
                        format!("parameter {} declared here", param.name),
                    )],
                )
            })
    }
}

#[cfg(test)]
mod tests;
