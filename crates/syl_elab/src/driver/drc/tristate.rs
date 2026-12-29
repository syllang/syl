use super::projection::same_enable;
use crate::driver::{DriveFact, place::DriverObjectTable};
use crate::eir::{EirBinaryOp, EirExpr, EirSelectArm, EirUnaryOp};
use std::collections::BTreeMap;

#[non_exhaustive]
pub(super) struct DriveConflict<'a> {
    previous: &'a DriveFact,
    current: &'a DriveFact,
    objects: &'a DriverObjectTable,
}

impl<'a> DriveConflict<'a> {
    pub(super) fn new(
        previous: &'a DriveFact,
        current: &'a DriveFact,
        objects: &'a DriverObjectTable,
    ) -> Self {
        Self {
            previous,
            current,
            objects,
        }
    }

    pub(super) fn can_conflict(&self) -> bool {
        self.classify(self.previous)
            .can_overlap(&self.classify(self.current))
    }
}

#[derive(Clone)]
enum DriveActivity {
    Inactive,
    Active(Option<BoolFormula>),
}

impl DriveActivity {
    fn can_overlap(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Inactive, _) | (_, Self::Inactive) => false,
            (Self::Active(Some(left)), Self::Active(Some(right))) => {
                !BoolProof::new(left, right).is_mutually_exclusive()
            }
            (Self::Active(_), Self::Active(_)) => true,
        }
    }
}

impl DriveConflict<'_> {
    fn classify(&self, drive: &DriveFact) -> DriveActivity {
        let Some(value) = drive.value() else {
            return DriveActivity::Active(Some(BoolFormula::True));
        };
        self.classify_expr(value)
    }

    fn classify_expr(&self, expr: &EirExpr) -> DriveActivity {
        match expr {
            EirExpr::HighZ => DriveActivity::Inactive,
            EirExpr::Call { name, args }
                if name == "$resize" && matches!(args.as_slice(), [_, EirExpr::HighZ]) =>
            {
                DriveActivity::Inactive
            }
            EirExpr::Unsupported { .. } => DriveActivity::Active(None),
            EirExpr::Mux {
                cond,
                then_value,
                else_value,
            } => self.classify_mux(cond, then_value, else_value),
            EirExpr::Select { arms, default, .. } => self.classify_select(arms, default),
            _ => DriveActivity::Active(Some(BoolFormula::True)),
        }
    }

    fn classify_mux(
        &self,
        cond: &EirExpr,
        then_value: &EirExpr,
        else_value: &EirExpr,
    ) -> DriveActivity {
        let mut enables = Vec::new();
        if self.is_active_value(then_value) {
            enables.push(BoolFormula::from_expr(cond, self));
        }
        if self.is_active_value(else_value) {
            enables.push(BoolFormula::from_expr(cond, self).negated());
        }
        self.activity_from_enables(enables)
    }

    fn classify_select(&self, arms: &[EirSelectArm], default: &EirExpr) -> DriveActivity {
        if self.is_active_value(default) {
            return DriveActivity::Active(Some(BoolFormula::True));
        }
        let enables = arms
            .iter()
            .filter(|arm| self.is_active_value(arm.value()))
            .map(|arm| BoolFormula::from_expr(arm.guard(), self))
            .collect();
        self.activity_from_enables(enables)
    }

    fn activity_from_enables(&self, enables: Vec<BoolFormula>) -> DriveActivity {
        match enables.len() {
            0 => DriveActivity::Inactive,
            1 => DriveActivity::Active(enables.into_iter().next()),
            _ => DriveActivity::Active(Some(BoolFormula::Or(enables))),
        }
    }

    fn is_active_value(&self, expr: &EirExpr) -> bool {
        !matches!(self.classify_expr(expr), DriveActivity::Inactive)
    }
}

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Atom {
    key: String,
    shared: bool,
}

#[derive(Clone)]
enum BoolFormula {
    True,
    False,
    Atom(Atom),
    Not(Box<BoolFormula>),
    And(Vec<BoolFormula>),
    Or(Vec<BoolFormula>),
}

impl BoolFormula {
    fn from_expr(expr: &EirExpr, pair: &DriveConflict<'_>) -> Self {
        match expr {
            EirExpr::Bool(true) => Self::True,
            EirExpr::Bool(false) => Self::False,
            EirExpr::Unary {
                op: EirUnaryOp::Not,
                expr,
            } => Self::from_expr(expr, pair).negated(),
            // Select and mux guards are single-bit hardware expressions.
            // Shared factors can still exclude two drives even when their
            // other factors refer to different iterations.
            EirExpr::Binary {
                op: EirBinaryOp::AndAnd | EirBinaryOp::BitAnd,
                left,
                right,
            } => Self::And(vec![
                Self::from_expr(left, pair),
                Self::from_expr(right, pair),
            ]),
            EirExpr::Binary {
                op: EirBinaryOp::OrOr | EirBinaryOp::BitOr,
                left,
                right,
            } => Self::Or(vec![
                Self::from_expr(left, pair),
                Self::from_expr(right, pair),
            ]),
            _ => Self::Atom(Atom {
                key: expr.fact_key(),
                shared: same_enable(pair.previous, pair.current, pair.objects, expr),
            }),
        }
    }

    // A guard paired with its exact negation needs no DNF expansion. Check
    // every leaf for shared identity, including wide conjunctions that
    // would otherwise exceed the bounded term count.
    fn complements(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::True, Self::False) | (Self::False, Self::True) => true,
            (Self::Atom(a), Self::Not(b)) | (Self::Not(b), Self::Atom(a)) => {
                a.shared && matches!(b.as_ref(), Self::Atom(x) if x == a)
            }
            (Self::And(a), Self::Or(b)) | (Self::Or(a), Self::And(b)) => {
                a.len() == b.len() && a.iter().zip(b).all(|(x, y)| x.complements(y))
            }
            _ => false,
        }
    }

    fn negated(self) -> Self {
        match self {
            Self::True => Self::False,
            Self::False => Self::True,
            Self::Atom(_) => Self::Not(Box::new(self)),
            Self::Not(inner) => *inner,
            Self::And(items) => Self::Or(items.into_iter().map(Self::negated).collect()),
            Self::Or(items) => Self::And(items.into_iter().map(Self::negated).collect()),
        }
    }
}

struct BoolProof<'a> {
    left: &'a BoolFormula,
    right: &'a BoolFormula,
}

impl<'a> BoolProof<'a> {
    fn new(left: &'a BoolFormula, right: &'a BoolFormula) -> Self {
        Self { left, right }
    }

    fn is_mutually_exclusive(&self) -> bool {
        if self.left.complements(self.right) {
            return true;
        }
        let Some(left_terms) = Dnf::from_formula(self.left).terms else {
            return false;
        };
        let Some(right_terms) = Dnf::from_formula(self.right).terms else {
            return false;
        };
        left_terms
            .iter()
            .all(|left| right_terms.iter().all(|right| left.contradicts(right)))
    }
}

struct Dnf {
    terms: Option<Vec<BoolTerm>>,
}

impl Dnf {
    const MAX_TERMS: usize = 64;

    fn from_formula(formula: &BoolFormula) -> Self {
        Self {
            terms: Self::terms(formula),
        }
    }

    fn terms(formula: &BoolFormula) -> Option<Vec<BoolTerm>> {
        match formula {
            BoolFormula::True => Some(vec![BoolTerm::new()]),
            BoolFormula::False => Some(Vec::new()),
            BoolFormula::Atom(name) => Some(vec![BoolTerm::from_literal(name.clone(), true)]),
            BoolFormula::Not(inner) => match inner.as_ref() {
                BoolFormula::Atom(name) => Some(vec![BoolTerm::from_literal(name.clone(), false)]),
                _ => None,
            },
            BoolFormula::And(items) => {
                let mut product = vec![BoolTerm::new()];
                for item in items {
                    product = Self::and_terms(product, Self::terms(item)?)?;
                }
                Some(product)
            }
            BoolFormula::Or(items) => {
                let mut terms = Vec::new();
                for item in items {
                    terms.extend(Self::terms(item)?);
                    if terms.len() > Self::MAX_TERMS {
                        return None;
                    }
                }
                Some(terms)
            }
        }
    }

    fn and_terms(left: Vec<BoolTerm>, right: Vec<BoolTerm>) -> Option<Vec<BoolTerm>> {
        let mut out = Vec::new();
        for left_term in &left {
            for right_term in &right {
                if let Some(term) = left_term.merged(right_term) {
                    out.push(term);
                    if out.len() > Self::MAX_TERMS {
                        return None;
                    }
                }
            }
        }
        Some(out)
    }
}

#[derive(Clone)]
struct BoolTerm {
    literals: BTreeMap<Atom, bool>,
}

impl BoolTerm {
    fn new() -> Self {
        Self {
            literals: BTreeMap::new(),
        }
    }

    fn from_literal(name: Atom, value: bool) -> Self {
        let mut term = Self::new();
        term.literals.insert(name, value);
        term
    }

    fn merged(&self, other: &Self) -> Option<Self> {
        let mut merged = self.literals.clone();
        for (name, value) in &other.literals {
            if merged.get(name).is_some_and(|existing| existing != value) {
                return None;
            }
            merged.insert(name.clone(), *value);
        }
        Some(Self { literals: merged })
    }

    fn contradicts(&self, other: &Self) -> bool {
        // Terms within a drive share its iteration. Across drives, only a
        // shared atom can prove that the two enables exclude one another.
        self.literals.iter().any(|(name, value)| {
            name.shared && other.literals.get(name).is_some_and(|other| other != value)
        })
    }
}
