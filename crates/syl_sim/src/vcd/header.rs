use super::{
    reader::{VcdId, VcdSignal},
    tokens::{MAX_BITS, Tokens, invalid},
};
use std::{
    collections::{BTreeMap, HashMap},
    io::{self, BufRead},
};

pub(super) struct Net {
    pub id: VcdId,
    pub width: u32,
    pub selected: bool,
    pub parameter: bool,
}

#[derive(Default)]
pub(super) struct Header {
    pub nets: HashMap<String, Net>,
    pub signals: BTreeMap<String, VcdSignal>,
    pub timescale_fs: Option<u64>,
    pub source_digest: Option<(u32, String)>,
}

impl Header {
    pub(super) fn parse(tokens: &mut Tokens<impl BufRead>) -> io::Result<Self> {
        let mut header = Self::default();
        let mut buf = Vec::new();
        let mut prefix = String::new();
        let mut scopes = Vec::new();
        loop {
            match tokens.get(&mut buf)? {
                "$date" | "$version" => tokens.skip(&mut buf)?,
                "$comment" => match tokens.get(&mut buf)? {
                    "$end" => {}
                    super::DIGEST_MARKER => {
                        if header.source_digest.is_some() {
                            return Err(invalid("duplicate Syl source digest"));
                        }
                        let version = tokens
                            .get(&mut buf)?
                            .parse()
                            .map_err(|_| invalid("invalid Syl source digest version"))?;
                        let sha256 = tokens.get(&mut buf)?;
                        if !super::valid_digest(version, sha256) {
                            return Err(invalid("invalid Syl source digest"));
                        }
                        header.source_digest = Some((version, sha256.to_owned()));
                        tokens.end(&mut buf)?;
                    }
                    _ => tokens.skip(&mut buf)?,
                },
                "$timescale" => {
                    if header.timescale_fs.is_some() {
                        return Err(invalid("duplicate $timescale"));
                    }
                    header.timescale_fs = Some(timescale(tokens, &mut buf)?);
                }
                "$scope" => {
                    match tokens.get(&mut buf)? {
                        "module" | "task" | "function" | "begin" | "fork" | "generate"
                        | "struct" | "interface" | "package" => {}
                        kind => return Err(invalid(format!("unsupported scope kind {kind:?}"))),
                    }
                    scopes.push(prefix.len());
                    push_component(&mut prefix, tokens.get(&mut buf)?)?;
                    prefix.push('.');
                    tokens.end(&mut buf)?;
                }
                "$upscope" => {
                    let len = scopes.pop().ok_or_else(|| invalid("unmatched $upscope"))?;
                    prefix.truncate(len);
                    tokens.end(&mut buf)?;
                }
                "$var" => header.variable(tokens, &mut buf, &prefix)?,
                "$enddefinitions" => {
                    tokens.end(&mut buf)?;
                    if !scopes.is_empty() {
                        return Err(invalid("unclosed $scope"));
                    }
                    return Ok(header);
                }
                other => return Err(invalid(format!("unexpected header token {other:?}"))),
            }
        }
    }

    fn variable(
        &mut self,
        tokens: &mut Tokens<impl BufRead>,
        buf: &mut Vec<u8>,
        prefix: &str,
    ) -> io::Result<()> {
        let kind = tokens.get(buf)?;
        let parameter = kind == "parameter";
        match kind {
            "wire" | "reg" | "logic" | "bit" | "parameter" | "integer" | "time" | "supply0"
            | "supply1" | "tri" | "tri0" | "tri1" | "triand" | "trior" | "trireg" | "wand"
            | "wor" | "event" | "port" => {}
            kind => return Err(invalid(format!("unsupported VCD variable type {kind:?}"))),
        }
        let width = tokens.get(buf)?;
        let width: u32 = width
            .parse()
            .ok()
            .filter(|w| (1..=MAX_BITS).contains(w) && !width.starts_with('+'))
            .ok_or_else(|| invalid(format!("expected a width in 1..={MAX_BITS}")))?;
        // An identifier code may be any sequence of printable non-space ASCII,
        // including a literal '$end'. Its position disambiguates it from a command.
        let code = tokens.get(buf)?.to_owned();
        if !code.bytes().all(|b| b.is_ascii_graphic()) {
            return Err(invalid("expected a printable ASCII identifier code"));
        }
        let reference = tokens.get(buf)?;
        let mut path = prefix.to_owned();
        let mut range = None;
        if !reference.starts_with('\\')
            && let Some((base, subscripts)) = reference.rsplit_once('[')
            && subscripts.contains(':')
        {
            push_component(&mut path, base)?;
            range = Some(parse_range(subscripts, width)?);
        } else {
            push_component(&mut path, reference)?;
        }
        let next = tokens.get(buf)?;
        if next != "$end" {
            if range.is_some() || !next.starts_with('[') {
                return Err(invalid("expected a range or $end after variable name"));
            }
            let mut suffix = next.to_owned();
            while !suffix.ends_with(']') {
                let next = tokens.get(buf)?;
                if suffix.len() + next.len() > 64 || next == "$end" {
                    return Err(invalid("invalid variable range"));
                }
                suffix.push_str(next);
            }
            if suffix.contains(':') {
                range = Some(parse_range(&suffix[1..], width)?);
            } else {
                // An index is part of the reference. Keeping it prevents a
                // collection of separately traced bits from collapsing to one net.
                index(&suffix[1..suffix.len() - 1])?;
                path.push_str(&suffix);
            }
            tokens.end(buf)?;
        }

        let id = VcdId(self.nets.len());
        let net = self.nets.entry(code.clone()).or_insert(Net {
            id,
            width,
            selected: false,
            parameter,
        });
        net.parameter |= parameter;
        if net.width != width {
            return Err(invalid(format!("alias width differs for code {code:?}")));
        }
        let signal = VcdSignal {
            id: net.id,
            width,
            code,
            range,
        };
        if self.signals.insert(path.clone(), signal).is_some() {
            return Err(invalid(format!("duplicate signal path {path:?}")));
        }
        Ok(())
    }
}

fn timescale(tokens: &mut Tokens<impl BufRead>, buf: &mut Vec<u8>) -> io::Result<u64> {
    let text = tokens.get(buf)?;
    let (number, unit) = text.split_at(text.bytes().take_while(u8::is_ascii_digit).count());
    let scale = match number {
        "1" => 1,
        "10" => 10,
        "100" => 100,
        _ => return Err(invalid("expected $timescale magnitude 1, 10, or 100")),
    };
    let unit = if unit.is_empty() {
        tokens.get(buf)?
    } else {
        unit
    };
    let factor = match unit {
        "fs" => 1,
        "ps" => 1_000,
        "ns" => 1_000_000,
        "us" => 1_000_000_000,
        "ms" => 1_000_000_000_000,
        "s" => 1_000_000_000_000_000,
        _ => return Err(invalid(format!("invalid $timescale unit {unit:?}"))),
    };
    tokens.end(buf)?;
    Ok(scale * factor)
}

fn push_component(path: &mut String, name: &str) -> io::Result<()> {
    if name.is_empty() || name == "$end" || name.chars().any(char::is_control) {
        return Err(invalid("invalid scope or variable name"));
    }
    for ch in name.chars() {
        if matches!(ch, '.' | '\\') {
            path.push('\\');
        }
        path.push(ch);
    }
    if path.len() > 16 * 1024 {
        return Err(invalid("signal path exceeds 16 KiB"));
    }
    Ok(())
}

fn index(text: &str) -> io::Result<i64> {
    text.parse().map_err(|_| invalid("invalid VCD bit index"))
}

fn parse_range(text: &str, width: u32) -> io::Result<(i64, i64)> {
    let (left, right) = text
        .strip_suffix(']')
        .and_then(|s| s.split_once(':'))
        .ok_or_else(|| invalid("invalid VCD bit range"))?;
    let (left, right) = (index(left)?, index(right)?);
    if left.abs_diff(right) != u64::from(width - 1) {
        return Err(invalid("VCD bit range does not match declared width"));
    }
    Ok((left, right))
}
