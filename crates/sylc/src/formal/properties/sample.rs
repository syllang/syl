//! Evaluate before the rising edge commits. History advances on every active
//! edge, even if a particular property was disabled on that edge.
use super::{Expr, Kind, Properties};
use crate::formal::{Result, io_error, native::Failure, replay::mismatch};
use std::collections::BTreeMap;
use syl_sim::{Logic, Simulator, Value};
use syl_span::Span;

type Sample<'a> = BTreeMap<&'a str, Value>;

pub(in crate::formal) struct Monitor<'a> {
    set: &'a Properties,
    previous: Option<Sample<'a>>,
}

impl<'a> Monitor<'a> {
    pub fn new(set: &'a Properties) -> Self {
        Self {
            set,
            previous: None,
        }
    }

    pub fn sample(&mut self, sim: &Simulator) -> Result<Option<Failure>> {
        let current = self
            .set
            .signals
            .iter()
            .map(|(name, id)| (name.as_str(), sim.read(*id).clone()))
            .collect();
        let cycle = sim.cycle() + 1;
        // A violation of an assumption invalidates the whole sample, even
        // if the assertion appeared earlier in the document.
        for kind in [Kind::Assume, Kind::Assert] {
            for (p, history) in self
                .set
                .document
                .properties
                .iter()
                .zip(&self.set.needs_history)
            {
                if p.kind != kind || (*history && self.previous.is_none()) {
                    continue;
                }
                let check = |expr: &Expr| {
                    expr.eval(&current, self.previous.as_ref())
                        .map(|v| v.truth() == Logic::One)
                        .map_err(|e| {
                            mismatch(
                                Span::default(),
                                format!("cycle {cycle}, property.{}: {e}", p.name),
                            )
                        })
                };
                if !p.enable.as_ref().map(check).transpose()?.unwrap_or(true) || check(&p.expr)? {
                    continue;
                }
                if kind == Kind::Assume {
                    return Err(mismatch(
                        Span::default(),
                        format!("cycle {cycle} violates assumption property.{}", p.name),
                    ));
                }
                // Unique names make the declaration's canonical span unique.
                let declaration = serde_json::to_string(p).map_err(io_error)?;
                let start = self
                    .set
                    .canonical
                    .find(&declaration)
                    .ok_or_else(|| io_error("missing canonical property declaration"))?;
                return Ok(Some(Failure {
                    cycle,
                    path: format!("property.{}", p.name),
                    message: format!("property {} failed", p.name),
                    module: "properties.json".into(),
                    byte_start: start,
                    byte_end: start + declaration.len(),
                    properties_sha256: Some(self.set.properties_sha256.clone()),
                }));
            }
        }
        self.previous = Some(current);
        Ok(None)
    }
}

impl Expr {
    fn eval(&self, now: &Sample, previous: Option<&Sample>) -> std::result::Result<Value, String> {
        let eval = |e: &Expr| e.eval(now, previous);
        // Do not infer concrete values from unknown storage, even if an
        // expression could be simplified by short-circuiting an operand.
        let boolean = match self {
            Self::Port(name) => {
                let v = &now[name.as_str()];
                if !v.is_known() {
                    return Err(format!("unknown value on port {name}"));
                }
                return Ok(v.clone());
            }
            Self::Bits(bits) => return bits.parse(),
            Self::Past(e) => return e.eval(previous.ok_or("missing past sample")?, None),
            Self::Not(e) => eval(e)?.truth() == Logic::Zero,
            Self::Eq(v) => eval(&v[0])? == eval(&v[1])?,
            Self::Neq(v) => eval(&v[0])? != eval(&v[1])?,
            Self::And(v) | Self::Or(v) | Self::Implies(v) => {
                let a = eval(&v[0])?.truth() == Logic::One;
                let b = eval(&v[1])?.truth() == Logic::One;
                match self {
                    Self::And(_) => a && b,
                    Self::Or(_) => a || b,
                    _ => !a || b,
                }
            }
        };
        Ok(Value::from_u64(1, boolean.into()))
    }
}
