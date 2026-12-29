use super::{Access, Field, Register, RegisterMap, signed_bounds};
use std::fmt::Write;

impl RegisterMap {
    /// Render the register reference with byte offsets, field masks and hardware ports.
    pub fn markdown(&self) -> String {
        let mut out = format!("# `{}` register reference\n\n", self.name);
        description(&mut out, &self.description);
        writeln!(
            out,
            "The `bus` port is a `SimpleBus<{}, {}>.slave` with byte offsets aligned to {} bytes. \
             Strobe bit 0 selects bits 7–0. Only strobed bytes accept writes. \
             Unmapped and misaligned accesses and writes to entirely read-only words return `err = 1`. \
             Writes and errors return zero data. Reserved bits read as zero and ignore writes.\n",
            self.address_width, self.data_width, self.data_width / 8
        ).unwrap();
        out.push_str(
            "A rising `clk` edge with `req_valid` and `req_ready` accepts a request. \
             A read captures the state just before that edge. The registered response \
             stays valid and stable until `rsp_ready`. The next request can transfer on \
             that same edge. Active-high synchronous `rst` suppresses handshakes and discards a pending response.\n\n\
             - **RO** reads a live input. Writes to mixed words ignore these bits.\n\
             - **RW** stores the selected write data.\n\
             - **W1C** stores sticky flags. Writing 1 clears a flag. A hardware set wins a simultaneous clear.\n\
             - **PULSE** outputs the selected write data for one cycle and reads as zero.\n\n",
        );

        let prefix = self.prefix();
        writeln!(
            out,
            "C and Rust constants start with `{prefix}_`. Each register defines `OFFSET`, \
             `RESET` for stored bits, and `RO_BITS`, `RW_BITS`, `W1C_BITS` and `PULSE_BITS` access masks. \
             Field names add `SHIFT`, `WIDTH` and `MASK`. \
             For mixed words, preserve the desired RW bits and set only the W1C and PULSE bits you intend to trigger.\n"
        ).unwrap();
        self.signed_reference(&mut out);
        for reg in &self.registers {
            writeln!(out, "## `{:#x}` · `{}`\n", reg.offset, reg.name).unwrap();
            description(&mut out, &reg.description);
            let digits = (self.data_width / 4) as usize;
            if reg.fields.iter().any(|field| field.reset.is_some()) {
                writeln!(out, "Stored reset value `0x{:0digits$x}`\n", reg.reset()).unwrap();
            }
            out.push_str(
                "| Bits | Field | Access | Mask | Reset | Hardware ports | Description |\n\
                          | --- | --- | --- | --- | --- | --- | --- |\n",
            );
            for field in reg.fields.iter().rev() {
                field_row(&mut out, reg, field, digits);
            }
            out.push('\n');
        }
        out
    }

    fn signed_reference(&self, out: &mut String) {
        if self.signed_fields().next().is_none() {
            return;
        }
        out.push_str(
            "## Signed fields\n\n\
             Each pair of two's complement helpers uses the prefix below. \
             In C and Rust, `_encode(value)` takes the low field bits and returns \
             them in position with all other register bits clear. `_decode(word)` \
             extracts and sign-extends the field. In Syl, `_encode(value)` produces \
             the raw field port bits and `_decode(raw)` interprets them as an `SInt`. \
             Access and byte strobes are unchanged.\n\n\
             | Field | Range | Syl | C | Rust | Helper prefix |\n\
             | --- | --- | --- | --- | --- | --- |\n",
        );
        for (reg, field) in self.signed_fields() {
            let (min, max) = signed_bounds(field.width);
            let host = field.host_width();
            writeln!(
                out,
                "| `{}.{}` | {min} to {max} | `SInt<{}>` | `int{host}_t` | `i{host}` | `{}` |",
                reg.name,
                field.name,
                field.width,
                self.codec_name(reg, field)
            )
            .unwrap();
        }
        out.push('\n');
    }
}

fn field_row(out: &mut String, reg: &Register, field: &Field, digits: usize) {
    let bits = if field.width == 1 {
        field.lsb.to_string()
    } else {
        format!("{}:{}", field.msb(), field.lsb)
    };
    let reset = match field.access {
        Access::Ro => "live".into(),
        _ if field.signed => {
            let bits = field.reset.unwrap_or_default();
            let shift = u64::BITS - field.width;
            let signed = ((bits << shift) as i64) >> shift;
            format!("`{bits:#x}` ({signed})")
        }
        _ => format!("`{:#x}`", field.reset.unwrap_or_default()),
    };
    let port = field.port(reg);
    let ports = match field.access {
        Access::Ro => format!("in `{port}`"),
        Access::W1c => format!("in `set_{}`, out `{port}`", field.stem(reg)),
        _ => format!("out `{port}`"),
    };
    writeln!(
        out,
        "| {bits} | `{}` | {} | `0x{:0digits$x}` | {reset} | {ports} | {} |",
        field.name,
        field.access.name().to_ascii_uppercase(),
        field.mask(),
        escape(&field.description)
    )
    .unwrap();
}

fn description(out: &mut String, text: &str) {
    if !text.is_empty() {
        writeln!(out, "{}\n", escape(text)).unwrap();
    }
}

// Descriptions are plain text, even in a table. Entity references keep delimiters,
// links and raw HTML inert. No user descriptions enter hardware or software code.
fn escape(text: &str) -> String {
    let mut escaped = String::new();
    for ch in text.chars() {
        if ch.is_ascii_punctuation() && !matches!(ch, '.' | ',' | '?') {
            write!(escaped, "&#{};", u32::from(ch)).unwrap();
        } else {
            escaped.push(ch);
        }
    }
    escaped
}
