use super::{StaticError, StaticEval};
use std::collections::BTreeMap;
use syl_span::Span;

/// Immutable, homogeneous rows, in traversal order. Group keys are ordered
/// separately, never used to choose a provider among equal candidates.
#[derive(Debug)]
#[non_exhaustive]
pub struct Records<T> {
    at: Span,
    rows: Vec<T>,
}

impl<T> Records<T> {
    fn empty(at: Span) -> Self {
        Self {
            at,
            rows: Vec::new(),
        }
    }

    pub fn rows(&self) -> &[T] {
        &self.rows
    }
}

impl StaticEval<'_, '_> {
    /// Collect incrementally. Do not reserve space from untrusted size hints.
    pub fn records<T>(
        &mut self,
        at: Span,
        values: impl IntoIterator<Item = T>,
    ) -> Result<Records<T>, StaticError> {
        self.step(at)?;
        let mut out = Records::empty(at);
        for value in values {
            self.step(at)?;
            Self::charge(&mut self.remaining.records, "record", at)?;
            out.rows.push(value);
        }
        Ok(out)
    }

    pub fn map<T, U>(
        &mut self,
        input: &Records<T>,
        project: impl Fn(&T) -> U,
    ) -> Result<Records<U>, StaticError> {
        self.step(input.at)?;
        let mut out = Records::empty(input.at);
        for row in input.rows() {
            self.step(input.at)?;
            Self::charge(&mut self.remaining.records, "record", input.at)?;
            out.rows.push(project(row));
        }
        Ok(out)
    }

    pub fn filter<T: Clone>(
        &mut self,
        input: &Records<T>,
        keep: impl Fn(&T) -> bool,
    ) -> Result<Records<T>, StaticError> {
        self.step(input.at)?;
        let mut out = Records::empty(input.at);
        for row in input.rows() {
            self.step(input.at)?;
            if keep(row) {
                Self::charge(&mut self.remaining.records, "record", input.at)?;
                out.rows.push(row.clone());
            }
        }
        Ok(out)
    }

    pub fn group_by<T: Clone, K: Ord>(
        &mut self,
        input: &Records<T>,
        key: impl Fn(&T) -> K,
    ) -> Result<BTreeMap<K, Records<T>>, StaticError> {
        self.step(input.at)?;
        let mut out = BTreeMap::new();
        for row in input.rows() {
            self.step(input.at)?;
            Self::charge(&mut self.remaining.records, "record", input.at)?;
            out.entry(key(row))
                .or_insert_with(|| Records::empty(input.at))
                .rows
                .push(row.clone());
        }
        Ok(out)
    }

    pub fn fold<T, A>(
        &mut self,
        input: &Records<T>,
        init: A,
        reduce: impl Fn(A, &T) -> A,
    ) -> Result<A, StaticError> {
        self.step(input.at)?;
        let mut acc = init;
        for row in input.rows() {
            self.step(input.at)?;
            acc = reduce(acc, row);
        }
        Ok(acc)
    }
}
