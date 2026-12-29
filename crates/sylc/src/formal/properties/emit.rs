use super::{Expr, Kind, Properties};
use crate::formal::harness::{Origin, identifier};
use std::{collections::BTreeMap, fmt::Write};

impl Properties {
    pub fn emit(&self, sv: &mut String, clock: &str) -> BTreeMap<usize, Origin> {
        if self.uses_past() {
            writeln!(sv, "  reg syl$history = 1'b0;").unwrap();
            writeln!(sv, "  always @(posedge {clock}) syl$history <= syl$active;").unwrap();
        }
        let first = sv.lines().count() + 1;
        let mut origins = BTreeMap::new();
        for (index, (p, history)) in self
            .document
            .properties
            .iter()
            .zip(&self.needs_history)
            .enumerate()
        {
            let action = match p.kind {
                Kind::Assert => "assert",
                Kind::Assume => "assume",
                Kind::Cover => "cover",
            };
            let mut guard = String::from("syl$active");
            if *history {
                guard.push_str(" && syl$history");
            }
            if let Some(v) = &p.enable {
                write!(guard, " && ({})", v.sv()).unwrap();
            }
            let path = format!("property.{}", p.name);
            // Keep each declaration on its own line for exact SMTBMC source matching.
            writeln!(
                sv,
                "  always @(posedge {clock}) if ({guard}) {action} ({}); // {path}",
                p.expr.sv(),
            )
            .unwrap();
            origins.insert(first + index, Origin { kind: action, path });
        }
        origins
    }
}

impl Expr {
    fn sv(&self) -> String {
        let binary =
            |args: &[Self; 2], op: &str| format!("({} {op} {})", args[0].sv(), args[1].sv());
        match self {
            Self::Port(name) => identifier(name),
            Self::Bits(bits) => format!("{}'b{bits}", bits.len()),
            Self::Not(v) => format!("(!{})", v.sv()),
            Self::Past(v) => format!("$past({})", v.sv()),
            Self::Eq(v) => binary(v, "=="),
            Self::Neq(v) => binary(v, "!="),
            Self::And(v) => binary(v, "&&"),
            Self::Or(v) => binary(v, "||"),
            Self::Implies(v) => format!("(!{} || {})", v[0].sv(), v[1].sv()),
        }
    }
}
