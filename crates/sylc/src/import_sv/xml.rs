//! Legacy Verilator --xml-only, as shipped in Ubuntu 24.04.
use super::{
    Result,
    abi::{Abi, Parameter, Port, Range},
    boundary::{self, Type},
    invalid,
    options::Request,
};
use roxmltree::{Document, Node};
use std::collections::{BTreeMap, BTreeSet};

pub(super) fn decode(text: &str, names: &[String], request: &Request) -> Result<Abi> {
    let tree = Document::parse(text)
        .map_err(|err| invalid(format!("unsupported Verilator XML: {err}")))?;
    let root = tree.root_element();
    let files = child(root, "files")?
        .children()
        .filter(|n| n.has_tag_name("file"))
        .map(|n| attr(n, "filename").map(String::from))
        .collect::<Result<Vec<_>>>()?;
    boundary::sources(names, files)?;
    let netlist = child(root, "netlist")?;
    let module = netlist
        .children()
        .find(|m| {
            m.has_tag_name("module")
                && m.attribute("name") == Some(request.module.as_str())
                && m.attribute("topModule") == Some("1")
        })
        .ok_or_else(|| invalid(format!("missing SV module '{}'", request.module)))?;
    let mut types = BTreeMap::new();
    let mut enum_bases = BTreeSet::new();
    for ty in child(netlist, "typetable")?
        .children()
        .filter(Node::is_element)
    {
        if ty.has_tag_name("paramtypedtype") {
            return Err(invalid("unsupported SV type parameters"));
        }
        if ty.has_tag_name("enumdtype") {
            enum_bases.insert(attr(ty, "sub_dtype_id")?);
        }
        types.insert(attr(ty, "id")?, ty);
    }
    let mut parameters = Vec::new();
    let mut ports = Vec::new();
    check_edges(request, module)?;
    for var in module.children().filter(Node::is_element) {
        if !var.has_tag_name("var") {
            continue;
        }
        let name = attr(var, "name")?;
        let resolve = || {
            boundary::shape(name, attr(var, "dtype_id")?, |id| {
                let node = types
                    .get(id)
                    .ok_or_else(|| invalid(format!("unknown SV type '{id}' for '{name}'")))?;
                // Legacy XML redirects enum ports to their shared integral
                // base type. A typedef at this boundary could be a nominal
                // enum or an alias of one, even if its width is known.
                if enum_bases.contains(id) && var.attribute("vartype") != node.attribute("name") {
                    return Err(invalid(format!(
                        "unsupported SV type for '{name}', Verilator XML cannot distinguish an enum from a typedef here"
                    )));
                }
                dtype(*node)
            })
        };
        if var.attribute("param") == Some("true") {
            let shape = resolve()?;
            let value = attr(child(var, "const")?, "name")?;
            parameters.push(Parameter::new(
                request,
                name,
                shape,
                boundary::constant(value)?,
            )?);
        } else if let Some(direction) = var.attribute("dir") {
            ports.push(Port::new(
                request,
                name,
                boundary::direction(direction, name)?,
                resolve()?,
            )?);
        } else if var.has_attribute("pinIndex") {
            return Err(invalid(format!("missing SV port direction for '{name}'")));
        }
    }
    Abi::new(request, parameters, ports)
}

fn attr<'a>(node: Node<'a, '_>, name: &str) -> Result<&'a str> {
    node.attribute(name)
        .ok_or_else(|| invalid(format!("missing Verilator XML attribute '{name}'")))
}

fn child<'a, 'input>(node: Node<'a, 'input>, name: &str) -> Result<Node<'a, 'input>> {
    node.children()
        .find(|n| n.has_tag_name(name))
        .ok_or_else(|| invalid(format!("missing Verilator XML element '{name}'")))
}

fn dtype<'a>(node: Node<'a, '_>) -> Result<Type<'a>> {
    Ok(match node.tag_name().name() {
        "basicdtype" => Type::Basic {
            keyword: attr(node, "name")?,
            range: match (node.attribute("left"), node.attribute("right")) {
                (None, None) => None,
                (Some(left), Some(right)) => Some(boundary::bounds(left, right)?),
                _ => return Err(invalid("incomplete SV type range")),
            },
            signed: node.attribute("signed") == Some("true"),
        },
        "refdtype" => Type::Alias(attr(node, "sub_dtype_id")?),
        "unpackarraydtype" => Type::Unpacked(attr(node, "sub_dtype_id")?, range(node)?),
        "packarraydtype" => Type::Packed(attr(node, "sub_dtype_id")?, range(node)?, None),
        kind => Type::Unsupported(kind),
    })
}

fn range(node: Node<'_, '_>) -> Result<Range> {
    let mut constants = child(node, "range")?.children().filter(Node::is_element);
    let mut bound = || {
        let n = constants
            .next()
            .filter(|n| n.has_tag_name("const"))
            .ok_or_else(|| invalid("unsupported SV array dimension"))?;
        let value = boundary::constant(attr(n, "name")?)?;
        i32::try_from(value)
            .map(|n| n as u32)
            .map_err(|_| invalid("unsupported SV range, expected nonnegative bounds"))
    };
    Ok(Range {
        left: bound()?,
        right: bound()?,
    })
}

fn check_edges(request: &Request, module: Node<'_, '_>) -> Result<()> {
    let mut controls = boundary::Controls::default();
    for node in module.descendants() {
        controls.instances |= node.has_tag_name("instance");
        if node.has_tag_name("sentree") {
            let mut edges = Vec::new();
            for item in node.children().filter(|n| n.has_tag_name("senitem")) {
                let edge = attr(item, "edgeType")?;
                if edge != "CHANGED" {
                    edges.push((attr(child(item, "varref")?, "name")?, edge));
                }
            }
            controls.events(request, edges)?;
        }
    }
    controls.finish(request)
}
