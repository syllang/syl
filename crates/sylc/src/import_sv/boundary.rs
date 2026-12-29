//! Shared interpretation of the elaborated Verilator boundary. JSON and XML
//! carry different pointer/range encodings but describe the same fixed ABI.
use super::{
    Result,
    abi::{Direction, Range, Shape},
    invalid,
    options::Request,
};
use std::collections::BTreeSet;

pub(super) enum Type<'a> {
    Basic {
        keyword: &'a str,
        range: Option<Range>,
        signed: bool,
    },
    Alias(&'a str),
    Packed(&'a str, Range, Option<bool>),
    Unpacked(&'a str, Range),
    Unsupported(&'a str),
}

pub(super) fn shape<'a>(
    name: &str,
    mut id: &'a str,
    lookup: impl Fn(&str) -> Result<Type<'a>>,
) -> Result<Shape> {
    let mut visited = BTreeSet::new();
    let mut shape = Shape::default();
    let mut packed_sign = None;
    while visited.insert(id) {
        match lookup(id)? {
            Type::Alias(next) => id = next,
            Type::Unpacked(next, range) => {
                if !shape.packed.is_empty() {
                    return Err(unsupported("packed array of unpacked values", name));
                }
                shape.unpacked.push(range);
                id = next;
            }
            Type::Packed(next, range, signed) => {
                if shape.packed.is_empty() {
                    packed_sign = signed;
                }
                shape.packed.push(range);
                id = next;
            }
            Type::Basic {
                keyword,
                range,
                signed,
            } => {
                if !matches!(
                    keyword,
                    "logic" | "bit" | "byte" | "shortint" | "int" | "longint" | "integer"
                ) {
                    return Err(unsupported(keyword, name));
                }
                // A packed array of a signed typedef is unsigned as a whole.
                // Legacy XML erases the outer signed flag and skips the typedef
                // node, making this indistinguishable from a signed vector.
                if !shape.packed.is_empty() && packed_sign.is_none() && signed {
                    return Err(invalid(format!(
                        "ambiguous signed packed array '{name}' in Verilator XML, use a Verilator with signed JSON types"
                    )));
                }
                if let Some(range) = range {
                    shape.packed.push(range);
                } else if !matches!(keyword, "logic" | "bit") {
                    return Err(invalid(format!("missing width for '{name}'")));
                }
                shape.signed = packed_sign.unwrap_or(signed);
                shape.two_state = !matches!(keyword, "logic" | "integer");
                return Ok(shape);
            }
            Type::Unsupported(kind) => return Err(unsupported(kind, name)),
        }
    }
    Err(invalid(format!("cyclic SV type for '{name}'")))
}

fn unsupported(kind: &str, name: &str) -> Box<syl_span::Diagnostic> {
    invalid(format!("unsupported SV type '{kind}' for '{name}'"))
}

pub(super) fn direction(raw: &str, name: &str) -> Result<Direction> {
    match raw {
        "INPUT" | "input" => Ok(Direction::Input),
        "OUTPUT" | "output" => Ok(Direction::Output),
        "INOUT" | "inout" => Ok(Direction::Inout),
        _ => Err(invalid(format!(
            "unsupported SV port direction '{raw}' for '{name}'"
        ))),
    }
}

pub(super) fn constant(literal: &str) -> Result<u64> {
    let unsupported = || {
        invalid(format!(
            "expected a known integral SV constant (at most 64 bits), got '{literal}'"
        ))
    };
    let (width, digits) = literal.split_once('\'').ok_or_else(unsupported)?;
    let width = width
        .parse::<u32>()
        .ok()
        .filter(|width| (1..=64).contains(width))
        .ok_or_else(unsupported)?;
    let hex = digits
        .strip_prefix("sh")
        .or_else(|| digits.strip_prefix('h'))
        .ok_or_else(unsupported)?;
    u64::from_str_radix(hex, 16)
        .ok()
        .filter(|value| width == 64 || value >> width == 0)
        .ok_or_else(unsupported)
}

pub(super) fn bounds(left: &str, right: &str) -> Result<Range> {
    let parse = |text: &str| {
        text.parse::<u32>()
            .ok()
            .filter(|n| *n <= i32::MAX as u32)
            .ok_or_else(|| {
                invalid(format!(
                    "unsupported SV range '{left}:{right}', expected nonnegative bounds"
                ))
            })
    };
    Ok(Range {
        left: parse(left)?,
        right: parse(right)?,
    })
}

// An edge on a top input cannot silently become a domainless data port.
// Clock/reset declarations on forwarded signals remain caller contracts.
#[derive(Default)]
pub(super) struct Controls {
    clock_edge: bool,
    reset_edge: bool,
    pub instances: bool,
}

impl Controls {
    pub fn events<'a>(
        &mut self,
        request: &Request,
        edges: impl IntoIterator<Item = (&'a str, &'a str)>,
    ) -> Result<()> {
        let mut clock = false;
        let mut reset = false;
        for (name, edge) in edges {
            if request.clock.as_deref() == Some(name) && edge == "POS" {
                clock = true;
            } else if request.reset.as_ref().is_some_and(|r| {
                r.name == name && r.asynchronous && edge == if r.low { "NEG" } else { "POS" }
            }) {
                reset = true;
            } else {
                return Err(invalid(format!(
                    "SV edge '{edge}' on '{name}' requires a matching --clock or asynchronous --reset"
                )));
            }
        }
        if reset && !clock {
            return Err(invalid(
                "asynchronous --reset edge needs the declared --clock edge in the same SV event list",
            ));
        }
        self.clock_edge |= clock;
        self.reset_edge |= reset;
        Ok(())
    }

    pub fn finish(self, request: &Request) -> Result<()> {
        if !self.instances
            && self.clock_edge
            && !self.reset_edge
            && let Some(reset) = &request.reset
            && reset.asynchronous
        {
            return Err(invalid(format!(
                "no asynchronous reset edge on '{}' in clocked SV module",
                reset.name
            )));
        }
        Ok(())
    }
}

pub(super) fn sources(names: &[String], files: impl IntoIterator<Item = String>) -> Result<()> {
    let mut remaining: BTreeSet<_> = names.iter().map(String::as_str).collect();
    for file in files {
        if !remaining.remove(file.as_str())
            && !matches!(
                file.as_str(),
                "<verilated_std>" | "<verilated_std_waiver>" | "<built-in>" | "<command-line>"
            )
        {
            return Err(invalid(format!(
                "unexpected SV dependency '{file}', supply standalone sources without includes"
            )));
        }
    }
    if let Some(name) = remaining.first() {
        return Err(invalid(format!(
            "missing SV source '{name}' in Verilator file metadata"
        )));
    }
    Ok(())
}
