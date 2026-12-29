//! Decode only the elaborated boundary from Verilator's --json-only output.
use super::{
    Result,
    abi::{Abi, Parameter, Port, Range},
    boundary::{self, Type},
    invalid,
    options::Request,
};
use serde::Deserialize;
use serde_json::Value;
use std::{borrow::Cow, collections::BTreeMap};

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
    // Since 5.053, anonymous statements (e.g. ALWAYS and ASSIGN) omit
    // the empty name. VAR nodes still require a name at the boundary.
    #[serde(default)]
    name: String,
    direction: Option<String>,
    #[serde(rename = "varType")]
    var_type: Option<String>,
    dtypep: Option<String>,
    #[serde(default)]
    valuep: Vec<Expression>,
    #[serde(default)]
    sentreep: Vec<Value>,
    // Verilator switched from BEGIN.stmtsp to GENBLOCK.itemsp.
    #[serde(default, alias = "stmtsp")]
    itemsp: Vec<Statement>,
}

#[derive(Deserialize)]
struct Expression {
    #[serde(rename = "type")]
    kind: String,
    // Other initializers can be anonymous. A parameter's CONST name
    // is its literal and must pass the integral constant parser.
    #[serde(default)]
    name: String,
}

#[derive(Deserialize)]
struct Misc {
    #[serde(default)]
    typesp: Vec<Value>,
}

pub(super) fn has_signed_types(bytes: &[u8]) -> Result<bool> {
    let tree: Netlist = serde_json::from_slice(bytes)
        .map_err(|err| invalid(format!("unsupported Verilator probe JSON: {err}")))?;
    let mut basic = false;
    let mut packed = false;
    for ty in tree.miscsp.iter().flat_map(|m| &m.typesp) {
        if ty["signed"] == true {
            basic |= ty["type"] == "BASICDTYPE" && ty["keyword"] == "logic" && ty["range"] == "2:0";
            packed |= ty["type"] == "PACKARRAYDTYPE" && ty["declRange"] == "[1:0]";
        }
    }
    Ok(basic && packed)
}

// Verilator 5.052 prints non-ASCII path bytes as C octal escapes in
// tree.meta.json, even in the realpath field that serde skips. Translate
// only high bytes. ASCII escapes, including literal backslashes, remain
// subject to normal JSON parsing and staged filenames are still checked.
fn metadata_json(bytes: &[u8]) -> Cow<'_, [u8]> {
    let mut normalized = Vec::new();
    let mut start = 0;
    let mut pos = 0;
    while let Some(&byte) = bytes.get(pos) {
        if byte != b'\\' {
            pos += 1;
        } else if let [a @ b'2'..=b'3', b @ b'0'..=b'7', c @ b'0'..=b'7', ..] = bytes[pos + 1..] {
            normalized.extend_from_slice(&bytes[start..pos]);
            normalized.push(((a - b'0') << 6) | ((b - b'0') << 3) | (c - b'0'));
            pos += 4;
            start = pos;
        } else {
            // Keep an existing escape together, e.g. \\ followed by digits.
            pos += 2;
        }
    }
    if start == 0 {
        return Cow::Borrowed(bytes);
    }
    normalized.extend_from_slice(&bytes[start..]);
    Cow::Owned(normalized)
}

pub(super) fn decode(
    bytes: &[u8],
    meta: &[u8],
    names: &[String],
    request: &Request,
) -> Result<Abi> {
    #[derive(Deserialize)]
    struct Metadata {
        files: BTreeMap<String, Source>,
    }
    #[derive(Deserialize)]
    struct Source {
        filename: String,
    }
    let metadata: Metadata = serde_json::from_slice(&metadata_json(meta))
        .map_err(|err| invalid(format!("unsupported Verilator file metadata: {err}")))?;
    boundary::sources(
        names,
        metadata.files.into_values().map(|file| file.filename),
    )?;
    let tree: Netlist = serde_json::from_slice(bytes)
        .map_err(|err| invalid(format!("unsupported Verilator JSON tree: {err}")))?;
    let module = tree
        .modulesp
        .iter()
        .find(|m| m.kind == "MODULE" && m.name == request.module)
        .ok_or_else(|| invalid(format!("missing SV module '{}'", request.module)))?;
    let mut types = BTreeMap::new();
    for ty in tree.miscsp.iter().flat_map(|m| &m.typesp) {
        if ty["type"] == "PARAMTYPEDTYPE" {
            return Err(invalid("unsupported SV type parameters"));
        }
        types.insert(field(ty, "addr")?, ty);
    }
    let mut parameters = Vec::new();
    let mut ports = Vec::new();
    let mut controls = boundary::Controls::default();
    for var in &module.stmtsp {
        check_edges(request, var, &mut controls)?;
        if var.kind != "VAR" {
            continue;
        }
        if var.name.is_empty() {
            return Err(invalid("missing Verilator JSON name for VAR"));
        }
        let name = &var.name;
        let resolve = || {
            boundary::shape(name, var.dtypep.as_deref().unwrap_or_default(), |id| {
                let ty = types
                    .get(id)
                    .ok_or_else(|| invalid(format!("unknown SV type '{id}' for '{name}'")))?;
                dtype(ty)
            })
        };
        if var.var_type.as_deref() == Some("GPARAM") {
            let shape = resolve()?;
            let [constant] = var.valuep.as_slice() else {
                return Err(invalid(format!("expected a constant parameter '{name}'")));
            };
            if constant.kind != "CONST" {
                return Err(invalid(format!(
                    "unsupported non-integral parameter '{name}'"
                )));
            }
            parameters.push(Parameter::new(
                request,
                name,
                shape,
                boundary::constant(&constant.name)?,
            )?);
        } else if var.direction.as_deref() != Some("NONE") {
            let direction =
                boundary::direction(var.direction.as_deref().unwrap_or_default(), name)?;
            ports.push(Port::new(request, name, direction, resolve()?)?);
        }
    }
    controls.finish(request)?;
    Abi::new(request, parameters, ports)
}

fn field<'a>(node: &'a Value, name: &str) -> Result<&'a str> {
    node[name]
        .as_str()
        .ok_or_else(|| invalid(format!("missing Verilator JSON field '{name}'")))
}

fn dtype(node: &Value) -> Result<Type<'_>> {
    Ok(match field(node, "type")? {
        "BASICDTYPE" => Type::Basic {
            keyword: field(node, "keyword")?,
            range: node
                .get("range")
                .map(|raw| range(raw.as_str().unwrap_or_default()))
                .transpose()?,
            signed: node["signed"] == true,
        },
        "REFDTYPE" => Type::Alias(field(node, "refDTypep")?),
        "UNPACKARRAYDTYPE" => {
            Type::Unpacked(field(node, "refDTypep")?, range(field(node, "declRange")?)?)
        }
        "PACKARRAYDTYPE" => Type::Packed(
            field(node, "refDTypep")?,
            range(field(node, "declRange")?)?,
            Some(node["signed"] == true),
        ),
        kind => Type::Unsupported(kind),
    })
}

fn range(raw: &str) -> Result<Range> {
    let bounds = raw
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(raw);
    let (left, right) = bounds
        .split_once(':')
        .ok_or_else(|| invalid(format!("unsupported SV range '{raw}'")))?;
    boundary::bounds(left, right)
}

fn check_edges(
    request: &Request,
    stmt: &Statement,
    controls: &mut boundary::Controls,
) -> Result<()> {
    controls.instances |= stmt.kind == "CELL";
    for item in &stmt.itemsp {
        check_edges(request, item, controls)?;
    }
    for tree in &stmt.sentreep {
        let senses = tree["sensesp"]
            .as_array()
            .ok_or_else(|| invalid("unsupported SV sensitivity list"))?;
        let mut edges = Vec::new();
        for sense in senses {
            let edge = field(sense, "edgeType")?;
            if edge == "CHANGED" {
                continue;
            }
            let signal = &sense["sensp"][0];
            if signal["type"] != "VARREF" {
                return Err(invalid("unsupported SV edge expression"));
            }
            edges.push((field(signal, "name")?, edge));
        }
        controls.events(request, edges)?;
    }
    Ok(())
}

#[cfg(test)]
#[path = "json_test.rs"]
mod tests;
