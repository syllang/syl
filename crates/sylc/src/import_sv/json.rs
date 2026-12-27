//! Decode only the elaborated top boundary. No SystemVerilog token or expression parsing.
use super::{
    Result,
    abi::{Abi, Direction, Parameter, Port, Range, Shape},
    invalid,
    options::Request,
};
use serde::Deserialize;
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Deserialize)]
struct Netlist {
    modulesp: Vec<Module>,
    miscsp: Vec<Misc>,
}

#[derive(Deserialize)]
struct Module {
    #[serde(rename = "type")]
    kind: String,
    name: String,
    #[serde(default)]
    stmtsp: Vec<Statement>,
}

// Ignore implementation expressions and child logic. Real IP trees can be
// much deeper than serde_json's recursion limit for generic JSON values.
#[derive(Deserialize)]
struct Statement {
    #[serde(rename = "type")]
    kind: String,
    name: String,
    direction: Option<String>,
    #[serde(rename = "varType")]
    var_type: Option<String>,
    dtypep: Option<String>,
    #[serde(default)]
    valuep: Vec<Value>,
    #[serde(default)]
    sentreep: Vec<Value>,
}

#[derive(Deserialize)]
struct Misc {
    #[serde(default)]
    typesp: Vec<Value>,
}

pub(super) fn decode(bytes: &[u8], request: &Request) -> Result<Abi> {
    let tree: Netlist = serde_json::from_slice(bytes)
        .map_err(|err| invalid(format!("unsupported Verilator JSON tree: {err}")))?;
    let module = tree
        .modulesp
        .iter()
        .find(|m| m.kind == "MODULE" && m.name == request.module)
        .ok_or_else(|| invalid(format!("missing SV module '{}'", request.module)))?;
    let mut types = BTreeMap::new();
    for ty in tree.miscsp.iter().flat_map(|m| &m.typesp) {
        types.insert(field(ty, "addr")?, ty);
    }
    let mut parameters = Vec::new();
    let mut ports = Vec::new();
    for var in &module.stmtsp {
        if var.kind == "ALWAYS" {
            check_edges(request, var)?;
        }
        if var.kind != "VAR" {
            continue;
        }
        let name = &var.name;
        let resolve = || shape(&types, var);
        if var.var_type.as_deref() == Some("GPARAM") {
            let shape = resolve()?;
            let [constant] = var.valuep.as_slice() else {
                return Err(invalid(format!("expected a constant parameter '{name}'")));
            };
            let value = field(constant, "name")?;
            let bits = value
                .split_once('\'')
                .map(|(_, digits)| digits.trim_start_matches('s'))
                .and_then(|digits| digits.strip_prefix('h'))
                .and_then(|digits| u64::from_str_radix(digits, 16).ok())
                .filter(|_| constant["type"] == "CONST")
                .ok_or_else(|| {
                    invalid(format!(
                        "expected known integral parameter '{name}', got '{value}'"
                    ))
                })?;
            parameters.push(Parameter::new(request, name, shape, bits)?);
            continue;
        }
        let direction = match var.direction.as_deref() {
            Some("NONE") => continue,
            Some("INPUT") => Direction::Input,
            Some("OUTPUT") => Direction::Output,
            Some("INOUT") => Direction::Inout,
            _ => {
                return Err(invalid(format!(
                    "unsupported SV port direction for '{name}'"
                )));
            }
        };
        ports.push(Port::new(request, name, direction, resolve()?)?);
    }
    Abi::new(request, parameters, ports)
}

fn field<'a>(node: &'a Value, name: &str) -> Result<&'a str> {
    node[name]
        .as_str()
        .ok_or_else(|| invalid(format!("missing Verilator JSON field '{name}'")))
}

fn shape(types: &BTreeMap<&str, &Value>, var: &Statement) -> Result<Shape> {
    let mut id = var.dtypep.as_deref().unwrap_or_default();
    let mut shape = Shape::default();
    for _ in 0..types.len() {
        let node = types
            .get(id)
            .ok_or_else(|| invalid(format!("unknown SV type '{id}' for '{}'", var.name)))?;
        match field(node, "type")? {
            "BASICDTYPE" => {
                let kw = field(node, "keyword")?;
                if !matches!(
                    kw,
                    "logic" | "bit" | "byte" | "shortint" | "int" | "longint" | "integer"
                ) {
                    return Err(invalid(format!(
                        "unsupported SV type '{kw}' for '{}'",
                        var.name
                    )));
                }
                if let Some(raw) = node.get("range") {
                    shape.packed.push(range(raw.as_str().unwrap_or_default())?);
                } else if !matches!(kw, "logic" | "bit") {
                    return Err(invalid(format!("missing width for '{}'", var.name)));
                }
                shape.signed = node["signed"] == true;
                return Ok(shape);
            }
            "REFDTYPE" => id = field(node, "refDTypep")?,
            "PACKARRAYDTYPE" => {
                shape.packed.push(range(field(node, "declRange")?)?);
                id = field(node, "refDTypep")?;
            }
            kind => {
                return Err(invalid(format!(
                    "unsupported SV type '{kind}' for '{}'",
                    var.name
                )));
            }
        }
    }
    Err(invalid(format!(
        "cyclic or missing SV type for '{}'",
        var.name
    )))
}

fn range(raw: &str) -> Result<Range> {
    let malformed = || {
        invalid(format!(
            "unsupported SV range '{raw}', expected nonnegative bounds"
        ))
    };
    let bounds = raw
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(raw);
    let (left, right) = bounds.split_once(':').ok_or_else(malformed)?;
    let parse = |text: &str| {
        text.parse::<u32>()
            .ok()
            .filter(|n| *n <= i32::MAX as u32)
            .ok_or_else(malformed)
    };
    Ok(Range {
        left: parse(left)?,
        right: parse(right)?,
    })
}

// An edge on a top input cannot silently become a domainless data port.
// Clock/reset declarations on forwarded signals remain caller contracts.
fn check_edges(request: &Request, stmt: &Statement) -> Result<()> {
    for tree in &stmt.sentreep {
        let senses = tree["sensesp"]
            .as_array()
            .ok_or_else(|| invalid("unsupported SV sensitivity list"))?;
        for sense in senses {
            let edge = field(sense, "edgeType")?;
            if edge == "CHANGED" {
                continue;
            }
            let signal = &sense["sensp"][0];
            let name = field(signal, "name")?;
            let clock = request.clock.as_deref() == Some(name) && edge == "POS";
            let reset = request.reset.as_ref().is_some_and(|r| {
                r.name == name && r.asynchronous && edge == if r.low { "NEG" } else { "POS" }
            });
            if signal["type"] != "VARREF" || !(clock || reset) {
                return Err(invalid(format!(
                    "SV edge '{edge}' on '{name}' requires a matching --clock or asynchronous --reset"
                )));
            }
        }
    }
    Ok(())
}
