//! A small property language shared by harness generation and reference replay.
//! The raw document is validated against the concrete top before either use.
mod emit;
mod sample;

use super::{MAX_PROPERTY_BYTES, Result, invalid, io_error, plan::Environment, schema};
use serde::{Deserialize, Serialize, de::IntoDeserializer};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io::Read,
    path::Path,
};
use syl_sim::{HwDirection, SignalId, SimDesign};

pub(super) use sample::Monitor;

const MAX_NODES: usize = 1024;
const MAX_WIDTH: u32 = 4096;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Document {
    schema_version: u32,
    #[serde(deserialize_with = "schema::objects")]
    properties: Vec<Property>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Property {
    name: String,
    #[serde(deserialize_with = "kind")]
    kind: Kind,
    expr: Expr,
    #[serde(
        default,
        deserialize_with = "schema::present",
        skip_serializing_if = "Option::is_none"
    )]
    enable: Option<Expr>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Kind {
    Assert,
    Assume,
    Cover,
}

// Unit enum variants also accept {"assert":null} by default.
fn kind<'de, D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Kind, D::Error> {
    Kind::deserialize(String::deserialize(d)?.into_deserializer())
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Expr {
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

/// Only this checked form can supply executable statements or replay samples.
#[derive(Debug, Serialize)]
pub(super) struct Properties {
    #[serde(rename = "properties")]
    pub document: Document,
    pub properties_sha256: String,
    #[serde(skip)]
    pub canonical: String,
    #[serde(skip)]
    signals: BTreeMap<String, SignalId>,
    #[serde(skip)]
    needs_history: Vec<bool>,
}

impl Properties {
    pub fn load(path: &Path, design: &SimDesign, env: &Environment) -> Result<Self> {
        let mut bytes = Vec::new();
        File::open(path)
            .and_then(|file| {
                file.take(MAX_PROPERTY_BYTES as u64 + 1)
                    .read_to_end(&mut bytes)
            })
            .map_err(|e| io_error(format!("{}: {e}", path.display())))?;
        if bytes.len() > MAX_PROPERTY_BYTES {
            return Err(invalid("--properties exceeds 64 KiB"));
        }
        let doc = schema::read(bytes.as_slice())
            .map_err(|e| invalid(format!("{}: {e}", path.display())))?;
        Self::bind(doc, design, env)
    }

    pub fn bind(document: Document, design: &SimDesign, env: &Environment) -> Result<Self> {
        if document.schema_version != 1 || !(1..=64).contains(&document.properties.len()) {
            return Err(invalid(
                "expected property schema_version 1 and 1..64 properties",
            ));
        }
        if document
            .properties
            .iter()
            .filter(|p| p.kind == Kind::Cover)
            .count()
            > 1
        {
            return Err(invalid("only one named cover is supported"));
        }
        let mut names = BTreeSet::new();
        let mut bindings = Bindings {
            design,
            env,
            signals: BTreeMap::new(),
            nodes: 0,
            past: false,
        };
        let mut needs_history = Vec::new();
        for p in &document.properties {
            if p.name.len() > 64
                || super::plan::check_name(&p.name).is_err()
                || !names.insert(&p.name)
            {
                return Err(invalid(format!(
                    "expected a unique property identifier of at most 64 characters, got {:?}",
                    p.name
                )));
            }
            bindings.past = false;
            for expr in std::iter::once(&p.expr).chain(p.enable.as_ref()) {
                let width = bindings
                    .width(expr, p.kind, 1, false)
                    .map_err(|reason| invalid(format!("property {}: {reason}", p.name)))?;
                if width != 1 {
                    return Err(invalid(format!(
                        "property {}: expr and enable must be single-bit",
                        p.name
                    )));
                }
            }
            needs_history.push(bindings.past);
        }
        let canonical = serde_json::to_string(&document).map_err(io_error)?;
        if canonical.len() > MAX_PROPERTY_BYTES {
            return Err(invalid("property document exceeds 64 KiB"));
        }
        let properties_sha256 = format!("{:x}", Sha256::digest(canonical.as_bytes()));
        Ok(Self {
            document,
            properties_sha256,
            canonical,
            signals: bindings.signals,
            needs_history,
        })
    }

    pub fn uses_past(&self) -> bool {
        self.needs_history.contains(&true)
    }

    pub fn assertions(&self) -> impl Iterator<Item = String> {
        self.document
            .properties
            .iter()
            .filter(|p| p.kind == Kind::Assert)
            .map(|p| format!("property.{}", p.name))
    }

    pub fn covers(&self) -> impl Iterator<Item = &str> {
        self.document
            .properties
            .iter()
            .filter(|p| p.kind == Kind::Cover)
            .map(|p| p.name.as_str())
    }

    pub fn assumptions(&self) -> usize {
        self.document
            .properties
            .iter()
            .filter(|p| p.kind == Kind::Assume)
            .count()
    }
}

struct Bindings<'a> {
    design: &'a SimDesign,
    env: &'a Environment,
    signals: BTreeMap<String, SignalId>,
    nodes: usize,
    past: bool,
}

impl Bindings<'_> {
    fn width(
        &mut self,
        expr: &Expr,
        kind: Kind,
        depth: usize,
        in_past: bool,
    ) -> std::result::Result<u32, String> {
        self.nodes += 1;
        if depth > 32 || self.nodes > MAX_NODES {
            return Err("limit of 32 levels or 1024 total expression nodes exceeded".into());
        }
        let width = match expr {
            Expr::Port(name) => {
                let p = self
                    .design
                    .top_ports()
                    .iter()
                    .find(|p| p.name == *name)
                    .ok_or_else(|| format!("unknown top port {name:?}"))?;
                if self.env.is_control(name) {
                    return Err(format!("clock or reset port {name:?} cannot be sampled"));
                }
                if kind == Kind::Assume && p.direction != HwDirection::In {
                    return Err(format!(
                        "assumptions can reference only inputs, got {name:?}"
                    ));
                }
                self.signals.insert(name.clone(), p.signal);
                self.design.signal(p.signal).width
            }
            Expr::Bits(bits) => {
                if !bits.bytes().all(|b| matches!(b, b'0' | b'1')) {
                    return Err("bits must be a binary string".into());
                }
                bits.len() as u32
            }
            Expr::Past(v) => {
                if in_past {
                    return Err("nested past is not supported".into());
                }
                self.past = true;
                self.width(v, kind, depth + 1, true)?
            }
            Expr::Not(v) => {
                if self.width(v, kind, depth + 1, in_past)? != 1 {
                    return Err("not requires one bit".into());
                }
                1
            }
            Expr::Eq(v) | Expr::Neq(v) | Expr::And(v) | Expr::Or(v) | Expr::Implies(v) => {
                let left = self.width(&v[0], kind, depth + 1, in_past)?;
                let right = self.width(&v[1], kind, depth + 1, in_past)?;
                if matches!(expr, Expr::Eq(_) | Expr::Neq(_)) {
                    if left != right {
                        return Err(format!(
                            "equality requires equal widths, got {left} and {right}"
                        ));
                    }
                } else if left != 1 || right != 1 {
                    return Err("logical operators require single-bit operands".into());
                }
                1
            }
        };
        if !(1..=MAX_WIDTH).contains(&width) {
            return Err("signal and literal widths must be in 1..4096".into());
        }
        Ok(width)
    }
}
