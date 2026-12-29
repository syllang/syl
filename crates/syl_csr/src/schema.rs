use super::{Access, Field, Register, RegisterMap, low_mask, signed_bounds};
use serde::Deserialize;
use std::collections::{BTreeMap, HashMap, hash_map::Entry};
use syl_span::{Diagnostic, DiagnosticRelatedInfo, SourceFile, SourceId, Span};
use syl_syntax::lexer::{Lexer, TokenKind};
use toml::Spanned;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    schema_version: Spanned<i64>,
    name: Spanned<String>,
    description: Option<Spanned<String>>,
    address_width: Spanned<i64>,
    data_width: Spanned<i64>,
    registers: Vec<InputRegister>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct InputRegister {
    name: Spanned<String>,
    description: Option<Spanned<String>>,
    offset: Spanned<i64>,
    fields: Vec<InputField>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct InputField {
    name: Spanned<String>,
    description: Option<Spanned<String>>,
    lsb: Spanned<i64>,
    width: Spanned<i64>,
    access: Spanned<String>,
    #[serde(default)]
    signed: bool,
    reset: Option<Spanned<Reset>>,
}

// TOML integers are signed. A quoted hex literal can use all 64 bits.
#[derive(Deserialize)]
#[serde(untagged)]
enum Reset {
    Integer(i64),
    Hex(String),
}

impl Reset {
    fn value(&self, width: u32, signed: bool) -> Option<u64> {
        match self {
            Self::Integer(n) if signed => {
                let (min, max) = signed_bounds(width);
                (min..=max)
                    .contains(n)
                    .then_some(*n as u64 & low_mask(width))
            }
            Self::Integer(n) => u64::try_from(*n).ok(),
            Self::Hex(s) => {
                let digits = s.strip_prefix("0x")?;
                if digits.len() > 16 || !digits.bytes().all(|c| c.is_ascii_hexdigit()) {
                    return None;
                }
                u64::from_str_radix(digits, 16).ok()
            }
        }
        .filter(|&value| value <= low_mask(width))
    }
}

pub(super) fn parse(file: &SourceFile) -> Result<RegisterMap, Vec<Diagnostic>> {
    let input: Input = toml::from_str(file.text()).map_err(|e| {
        let range = e.span().unwrap_or_default();
        vec![error(
            Span::new_in(file.id(), range.start, range.end),
            "E_CSR_SCHEMA",
            e.message(),
        )]
    })?;
    let check = Check {
        source: file.id(),
        diagnostics: vec![],
        stems: HashMap::new(),
    };
    check.map(input)
}

fn error(span: Span, code: &str, message: impl Into<String>) -> Diagnostic {
    Diagnostic::new(span, message)
        .with_code(code)
        .with_source("syl_csr")
}

struct Check {
    source: SourceId,
    diagnostics: Vec<Diagnostic>,
    stems: HashMap<String, Span>,
}

impl Check {
    fn span<T>(&self, input: &Spanned<T>) -> Span {
        let range = input.span();
        Span::new_in(self.source, range.start, range.end)
    }

    fn reject<T>(&mut self, value: &Spanned<T>, code: &str, message: impl Into<String>) {
        self.diagnostics
            .push(error(self.span(value), code, message));
    }

    fn map(mut self, input: Input) -> Result<RegisterMap, Vec<Diagnostic>> {
        if *input.schema_version.get_ref() != 1 {
            self.reject(
                &input.schema_version,
                "E_CSR_VERSION",
                "expected schema_version = 1",
            );
        }
        self.identifier(&input.name, true);
        let address = *input.address_width.get_ref();
        let data = *input.data_width.get_ref();
        if !(1..=32).contains(&address) {
            self.reject(
                &input.address_width,
                "E_CSR_WIDTH",
                "address_width must be in 1..=32",
            );
        }
        if !matches!(data, 8 | 16 | 32 | 64) {
            self.reject(
                &input.data_width,
                "E_CSR_WIDTH",
                "data_width must be 8, 16, 32 or 64 bits",
            );
        } else if (1..=32).contains(&address) && (1_i64 << address) < data / 8 {
            self.reject(
                &input.address_width,
                "E_CSR_WIDTH",
                "address space must fit a complete register",
            );
        }
        if input.registers.is_empty() {
            self.reject(
                &input.name,
                "E_CSR_EMPTY",
                "register map must contain at least one register",
            );
        }
        if !self.diagnostics.is_empty() {
            return Err(self.diagnostics);
        }

        let mut registers = Vec::new();
        let mut names = HashMap::new();
        let mut offsets = BTreeMap::new();
        let bytes = data / 8;
        for raw in input.registers {
            let valid_name =
                self.identifier(&raw.name, false) && self.unique(&mut names, &raw.name, "register");
            let offset = *raw.offset.get_ref();
            if !(0..=(1_i64 << address) - bytes).contains(&offset) {
                self.reject(
                    &raw.offset,
                    "E_CSR_RANGE",
                    format!("register must fit the {address}-bit byte address space"),
                );
            } else {
                if offset % bytes != 0 {
                    self.reject(
                        &raw.offset,
                        "E_CSR_ALIGNMENT",
                        format!("register offset must be a multiple of {bytes} bytes"),
                    );
                }
                let span = self.span(&raw.offset);
                if let Some((_, &first)) = offsets.range(offset - bytes + 1..offset + bytes).next()
                {
                    self.overlap(span, first, "register byte ranges overlap");
                }
                offsets.entry(offset).or_insert(span);
            }
            // Avoid constructing a separate flattened name for every child of
            // an invalid (possibly very long) or duplicate register.
            if !valid_name {
                continue;
            }
            let fields = self.fields(&raw.name, raw.fields, data);
            registers.push(Register {
                name: raw.name.into_inner(),
                description: self.description(raw.description),
                offset: offset as u32,
                fields,
            });
        }
        let description = self.description(input.description);
        if !self.diagnostics.is_empty() {
            return Err(self.diagnostics);
        }
        registers.sort_by_key(|r| r.offset);
        Ok(RegisterMap {
            name: input.name.into_inner(),
            description,
            address_width: address as u32,
            data_width: data as u32,
            registers,
        })
    }

    fn fields(&mut self, reg: &Spanned<String>, input: Vec<InputField>, data: i64) -> Vec<Field> {
        if input.is_empty() {
            self.reject(
                reg,
                "E_CSR_EMPTY",
                "register must contain at least one field",
            );
        }
        let mut names = HashMap::new();
        let mut occupied = Vec::new();
        let mut fields = Vec::new();
        for raw in input {
            if !self.identifier(&raw.name, false) || !self.unique(&mut names, &raw.name, "field") {
                continue;
            }
            self.check_stem(reg.get_ref(), &raw.name);
            let width = *raw.width.get_ref();
            let lsb = *raw.lsb.get_ref();
            if !(1..=data).contains(&width) {
                self.reject(
                    &raw.width,
                    "E_CSR_WIDTH",
                    format!("field width must be in 1..={data}"),
                );
                continue;
            }
            if !(0..=data - width).contains(&lsb) {
                self.reject(
                    &raw.lsb,
                    "E_CSR_RANGE",
                    format!("field of width {width} must fit in bits 0..={}", data - 1),
                );
                continue;
            }
            let width = width as u32;
            let mask = low_mask(width) << lsb;
            let span = self.span(&raw.lsb);
            if let Some(&(_, first)) = occupied.iter().find(|&&(bits, _)| mask & bits != 0) {
                self.overlap(span, first, "register fields overlap");
            } else {
                occupied.push((mask, span));
            }

            let Some(access) = Access::ALL
                .into_iter()
                .find(|a| a.name() == raw.access.get_ref())
            else {
                self.reject(
                    &raw.access,
                    "E_CSR_ACCESS",
                    "access must be ro, rw, w1c or pulse",
                );
                continue;
            };
            let reset = match (access, &raw.reset) {
                (Access::Ro | Access::Pulse, Some(value)) => {
                    self.reject(
                        value,
                        "E_CSR_RESET",
                        "ro and pulse fields cannot specify reset",
                    );
                    continue;
                }
                (Access::Rw | Access::W1c, None) => {
                    self.reject(
                        &raw.access,
                        "E_CSR_RESET",
                        "rw and w1c fields require reset",
                    );
                    continue;
                }
                (_, Some(value)) => {
                    let Some(reset) = value.get_ref().value(width, raw.signed) else {
                        let message = if raw.signed {
                            let (min, max) = signed_bounds(width);
                            format!(
                                "reset must be in {min}..={max} or a quoted 0x bit pattern fitting {width} bits"
                            )
                        } else {
                            format!(
                                "reset must fit {width} unsigned bits (integer or quoted 0x hex)"
                            )
                        };
                        self.reject(value, "E_CSR_RESET", message);
                        continue;
                    };
                    Some(reset)
                }
                (_, None) => None,
            };
            fields.push(Field {
                name: raw.name.into_inner(),
                description: self.description(raw.description),
                lsb: lsb as u32,
                width,
                access,
                signed: raw.signed,
                reset,
            });
        }
        fields.sort_by_key(|f| f.lsb);
        fields
    }

    // Flat ports and uppercased software symbols share this namespace.
    fn check_stem(&mut self, reg: &str, field: &Spanned<String>) {
        let stem = format!("{reg}_{}", field.get_ref()).to_ascii_uppercase();
        let span = self.span(field);
        match self.stems.entry(stem) {
            Entry::Vacant(slot) => {
                slot.insert(span);
            }
            Entry::Occupied(slot) => {
                self.diagnostics.push(
                    error(
                        span,
                        "E_CSR_NAME_COLLISION",
                        format!("generated field name {} collides", slot.key()),
                    )
                    .with_related(DiagnosticRelatedInfo::new(
                        *slot.get(),
                        "first field with this generated name",
                    )),
                );
            }
        }
    }

    fn overlap(&mut self, here: Span, prior: Span, message: &str) {
        self.diagnostics.push(
            error(here, "E_CSR_OVERLAP", message)
                .with_related(DiagnosticRelatedInfo::new(prior, "conflicting declaration")),
        );
    }

    fn unique(
        &mut self,
        names: &mut HashMap<String, Span>,
        name: &Spanned<String>,
        kind: &str,
    ) -> bool {
        let span = self.span(name);
        match names.entry(name.get_ref().to_ascii_uppercase()) {
            Entry::Vacant(slot) => {
                slot.insert(span);
                true
            }
            Entry::Occupied(slot) => {
                self.diagnostics.push(
                    error(
                        span,
                        "E_CSR_DUPLICATE",
                        format!("duplicate {kind} name (case insensitive)"),
                    )
                    .with_related(DiagnosticRelatedInfo::new(*slot.get(), "first declaration")),
                );
                false
            }
        }
    }

    fn identifier(&mut self, input: &Spanned<String>, cell: bool) -> bool {
        let name = input.get_ref().as_str();
        let first = name.as_bytes().first();
        let valid = first.is_some_and(u8::is_ascii_alphabetic)
            && name.len() <= 64
            && !name.contains("__")
            && !name.ends_with('_')
            && name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_');
        if !valid {
            self.reject(input, "E_CSR_NAME", "expected 1–64 ASCII letters, digits or single internal underscores, beginning with a letter");
            return false;
        }
        // Only the cell name is emitted verbatim as a SystemVerilog identifier.
        // An uppercase initial excludes every SV keyword; other names get prefixes.
        let reserved = !matches!(
            Lexer::new(name)
                .lex_all_partial()
                .tokens
                .first()
                .map(|t| &t.kind),
            Some(TokenKind::Ident(_))
        ) || matches!(
            name,
            "Bit"
                | "Bits"
                | "UInt"
                | "SInt"
                | "Clock"
                | "Reset"
                | "Domain"
                | "Str"
                | "bool"
                | "nat"
                | "string"
                | "compile_error"
        ) || (cell
            && (matches!(name, "SimpleBus" | "D") || reserved_file_name(name)));
        if reserved {
            self.reject(input, "E_CSR_NAME", "reserved identifier");
            false
        } else if cell && !first.is_some_and(u8::is_ascii_uppercase) {
            self.reject(
                input,
                "E_CSR_NAME",
                "cell name must start with an uppercase letter",
            );
            false
        } else {
            true
        }
    }

    fn description(&mut self, input: Option<Spanned<String>>) -> String {
        let Some(input) = input else {
            return String::new();
        };
        if input.get_ref().chars().any(|ch| {
            (ch.is_control() && !ch.is_ascii_whitespace())
                || matches!(ch, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        }) {
            self.reject(&input, "E_CSR_DESCRIPTION", "description contains a control or bidirectional formatting character");
        }
        input
            .get_ref()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
    }
}

fn reserved_file_name(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "STDINT")
        || matches!(
            upper.as_bytes(),
            [b'C', b'O', b'M', b'1'..=b'9'] | [b'L', b'P', b'T', b'1'..=b'9']
        )
}
