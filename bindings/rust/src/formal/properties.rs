use crate::{Error, Result};
use serde::Serialize;
use std::ops::Not;

/// An expression over concrete top ports, sampled before an active rising edge.
///
/// The compiler validates names, widths and time references against the selected
/// instance. Operators have no implicit truncation or signed interpretation.
#[derive(Clone, Debug, Serialize)]
pub struct Expr(Term);

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "lowercase")]
enum Term {
    Port(String),
    Bits(String),
    Not(Box<Expr>),
    Past(Box<Expr>),
    Eq(Box<[Expr; 2]>),
    Neq(Box<[Expr; 2]>),
    And(Box<[Expr; 2]>),
    Or(Box<[Expr; 2]>),
    Implies(Box<[Expr; 2]>),
}

/// Read a top-level signal by its physical port name.
pub fn port(name: impl Into<String>) -> Expr {
    Expr(Term::Port(name.into()))
}

/// A fixed-width, MSB-first literal containing only 0 and 1.
pub fn bits(binary: impl Into<String>) -> Expr {
    Expr(Term::Bits(binary.into()))
}

impl Expr {
    /// Read the preceding active sample. A property using `past` is skipped
    /// on the first active edge. Only one level of history is supported.
    pub fn past(self) -> Self {
        Self(Term::Past(Box::new(self)))
    }

    /// Compare two words of equal width.
    pub fn eq(self, other: Self) -> Self {
        Self(Term::Eq(Box::new([self, other])))
    }

    /// Compare two words of equal width for inequality.
    pub fn neq(self, other: Self) -> Self {
        Self(Term::Neq(Box::new([self, other])))
    }

    /// Boolean conjunction of two single-bit expressions.
    pub fn and(self, other: Self) -> Self {
        Self(Term::And(Box::new([self, other])))
    }

    /// Boolean disjunction of two single-bit expressions.
    pub fn or(self, other: Self) -> Self {
        Self(Term::Or(Box::new([self, other])))
    }

    /// Require `other` whenever this single-bit expression is true.
    pub fn implies(self, other: Self) -> Self {
        Self(Term::Implies(Box::new([self, other])))
    }
}

impl Not for Expr {
    type Output = Self;

    fn not(self) -> Self {
        Self(Term::Not(Box::new(self)))
    }
}

/// A named assertion, environment assumption or coverage goal.
#[derive(Debug, Clone, Serialize)]
pub struct Property {
    kind: Kind,
    name: String,
    expr: Expr,
    #[serde(skip_serializing_if = "Option::is_none")]
    enable: Option<Enable>,
}

#[derive(Debug, Clone)]
enum Enable {
    Condition(Expr),
    Repeated,
}

impl Enable {
    fn expr(&self) -> Result<&Expr> {
        match self {
            Self::Condition(condition) => Ok(condition),
            Self::Repeated => Err(Error::Invalid(
                "property.when() may only be called once. Combine conditions with .and()".into(),
            )),
        }
    }
}

impl Serialize for Enable {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        self.expr()
            .map_err(serde::ser::Error::custom)?
            .serialize(serializer)
    }
}

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "lowercase")]
enum Kind {
    Assert,
    Assume,
    Cover,
}

impl Property {
    fn new(kind: Kind, name: impl Into<String>, expr: Expr) -> Self {
        Self {
            kind,
            name: name.into(),
            expr,
            enable: None,
        }
    }

    /// A safety property that the design must satisfy.
    pub fn assert(name: impl Into<String>, expr: Expr) -> Self {
        Self::new(Kind::Assert, name, expr)
    }

    /// A restriction on inputs. Both the condition and the enable must be input-only.
    pub fn assume(name: impl Into<String>, expr: Expr) -> Self {
        Self::new(Kind::Assume, name, expr)
    }

    /// A reachability goal for [`super::Formal::cover_properties`].
    pub fn cover(name: impl Into<String>, expr: Expr) -> Self {
        Self::new(Kind::Cover, name, expr)
    }

    pub(super) fn assertion_name(&self) -> Option<&str> {
        matches!(self.kind, Kind::Assert).then_some(&self.name)
    }

    pub(super) fn cover_name(&self) -> Option<&str> {
        matches!(self.kind, Kind::Cover).then_some(&self.name)
    }

    /// Sample this property only when the enable is high. Set one enable
    /// per property. Use [`Expr::and`] to combine multiple conditions.
    pub fn when(mut self, enable: Expr) -> Self {
        self.enable = Some(match self.enable {
            None => Enable::Condition(enable),
            Some(_) => Enable::Repeated,
        });
        self
    }
}

// Bound recursion before serializing generated expressions. The compiler
// handles semantic checks such as widths and which ports may be sampled.
pub(super) fn document(properties: &[Property]) -> Result<Option<serde_json::Value>> {
    if properties.is_empty() {
        return Ok(None);
    }
    if properties.len() > 64 {
        return Err(Error::Invalid("at most 64 properties are allowed".into()));
    }
    let mut nodes = 0;
    for property in properties {
        check_size(&property.expr, 1, &mut nodes)?;
        if let Some(enable) = &property.enable {
            check_size(enable.expr()?, 1, &mut nodes)?;
        }
    }
    Ok(Some(
        serde_json::json!({"schema_version":1,"properties":properties}),
    ))
}

fn check_size(expr: &Expr, depth: usize, nodes: &mut usize) -> Result<()> {
    *nodes += 1;
    if depth > 32 || *nodes > 1024 {
        return Err(Error::Invalid(
            "properties exceed 32 levels or 1024 expression nodes".into(),
        ));
    }
    match &expr.0 {
        Term::Bits(_) | Term::Port(_) => Ok(()),
        Term::Not(child) | Term::Past(child) => check_size(child, depth + 1, nodes),
        Term::Eq(pair)
        | Term::Neq(pair)
        | Term::And(pair)
        | Term::Or(pair)
        | Term::Implies(pair) => {
            check_size(&pair[0], depth + 1, nodes)?;
            check_size(&pair[1], depth + 1, nodes)
        }
    }
}
