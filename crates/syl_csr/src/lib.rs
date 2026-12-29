//! Validate a TOML register map once and derive matching Syl, C, Rust and Markdown.

mod hardware;
mod reference;
mod schema;
mod software;

use syl_span::{Diagnostic, SourceFile};

/// A validated register map in ascending byte-offset and bit order.
#[derive(Debug)]
pub struct RegisterMap {
    name: String,
    description: String,
    address_width: u32,
    data_width: u32,
    registers: Vec<Register>,
}

impl RegisterMap {
    /// Parse and check schema version 1. Every diagnostic refers to the input file.
    pub fn parse_toml(file: &SourceFile) -> Result<Self, Vec<Diagnostic>> {
        schema::parse(file)
    }

    /// The Syl cell name, also suitable as a portable output file stem.
    pub fn name(&self) -> &str {
        &self.name
    }

    fn signed_fields(&self) -> impl Iterator<Item = (&Register, &Field)> {
        self.registers.iter().flat_map(|reg| {
            reg.fields
                .iter()
                .filter(|f| f.signed)
                .map(move |field| (reg, field))
        })
    }

    fn codec_name(&self, reg: &Register, field: &Field) -> String {
        format!("syl_{}_{}", self.name.to_ascii_lowercase(), field.stem(reg))
    }
}

#[derive(Debug)]
struct Register {
    name: String,
    description: String,
    offset: u32,
    fields: Vec<Field>,
}

impl Register {
    fn bits(&self, access: Access) -> u64 {
        self.fields
            .iter()
            .filter(|f| f.access == access)
            .fold(0, |mask, f| mask | f.mask())
    }

    fn reset(&self) -> u64 {
        self.fields
            .iter()
            .fold(0, |value, f| value | (f.reset.unwrap_or_default() << f.lsb))
    }
}

#[derive(Debug)]
struct Field {
    name: String,
    description: String,
    lsb: u32,
    width: u32,
    access: Access,
    signed: bool,
    reset: Option<u64>,
}

impl Field {
    fn mask(&self) -> u64 {
        low_mask(self.width) << self.lsb
    }

    fn msb(&self) -> u32 {
        self.lsb + self.width - 1
    }

    fn stem(&self, reg: &Register) -> String {
        format!("{}_{}", reg.name, self.name).to_ascii_lowercase()
    }

    fn port(&self, reg: &Register) -> String {
        format!("{}_{}", self.access.name(), self.stem(reg))
    }

    fn host_width(&self) -> u32 {
        self.width.next_power_of_two().max(8)
    }
}

fn low_mask(width: u32) -> u64 {
    u64::MAX >> (u64::BITS - width)
}

fn signed_bounds(width: u32) -> (i64, i64) {
    let max = (low_mask(width) >> 1) as i64;
    (-max - 1, max)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Access {
    Ro,
    Rw,
    W1c,
    Pulse,
}

impl Access {
    const ALL: [Self; 4] = [Self::Ro, Self::Rw, Self::W1c, Self::Pulse];

    fn name(self) -> &'static str {
        match self {
            Self::Ro => "ro",
            Self::Rw => "rw",
            Self::W1c => "w1c",
            Self::Pulse => "pulse",
        }
    }
}

#[cfg(test)]
mod tests;
