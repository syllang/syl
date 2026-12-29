//! Keep hardware names stable at the lexical boundary. A SystemVerilog
//! escaped identifier includes neither its leading backslash nor terminating
//! whitespace in the externally visible name.
use std::borrow::Cow;

pub(super) fn identifier(name: &str) -> Cow<'_, str> {
    if syl_sv_names::is_reserved(name) || name.starts_with('$') {
        Cow::Owned(format!("\\{name} "))
    } else {
        Cow::Borrowed(name)
    }
}

/// HWIR carries symbolic dimensions and parameter bindings as constant
/// expression strings. Rewrite only complete names. Already rendered
/// subexpressions (e.g. `$bits`), literals and system functions stay intact.
pub(super) fn symbolic(text: &str) -> Cow<'_, str> {
    let mut output = String::new();
    let bytes = text.as_bytes();
    let mut copied = 0;
    let mut pos = 0;
    while let Some(&c) = bytes.get(pos) {
        match c {
            b'\\' => {
                while bytes.get(pos).is_some_and(|b| !b.is_ascii_whitespace()) {
                    pos += 1;
                }
            }
            b'"' => {
                pos += 1;
                while let Some(&c) = bytes.get(pos) {
                    pos += 1;
                    match c {
                        b'\\' => pos += 1,
                        b'"' => break,
                        _ => {}
                    }
                }
            }
            b'/' if bytes.get(pos + 1) == Some(&b'*') => {
                pos += 2;
                pos += text[pos..].find("*/").map_or(bytes.len() - pos, |n| n + 2);
            }
            c if token_byte(c) => {
                let start = pos;
                while bytes.get(pos).is_some_and(|b| token_byte(*b)) {
                    pos += 1;
                }
                let token = &text[start..pos];
                if syl_sv_names::is_reserved(token) {
                    output.push_str(&text[copied..start]);
                    output.push('\\');
                    output.push_str(token);
                    output.push(' ');
                    copied = pos;
                }
            }
            _ => pos += 1,
        }
    }
    if copied == 0 {
        return Cow::Borrowed(text);
    }
    output.push_str(&text[copied..]);
    Cow::Owned(output)
}

fn token_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'$')
}

#[cfg(test)]
mod tests;
