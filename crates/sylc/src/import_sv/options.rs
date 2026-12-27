use super::{Result, invalid};
use std::{collections::BTreeMap, path::PathBuf};
use syl_syntax::lexer::{Lexer, TokenKind};

#[derive(clap::Args, Debug, PartialEq, Eq)]
pub(crate) struct Options {
    /// SystemVerilog module to elaborate. Use raw names without SV escapes.
    #[arg(long, value_name = "MODULE")]
    pub top: String,
    /// Syl extern and adapter name (default Syl_MODULE).
    #[arg(long, value_name = "CELL")]
    pub name: Option<String>,
    /// Destination for CELL.syl, CELL.sv and CELL.json.
    #[arg(long, value_name = "DIR")]
    pub out_dir: PathBuf,
    /// Specialize an integral parameter with a decimal value (repeatable).
    #[arg(long = "param", value_name = "NAME=INTEGER")]
    params: Vec<String>,
    /// Rename a port in the Syl declaration and adapter (repeatable).
    #[arg(long = "port", value_name = "SV=SYL")]
    ports: Vec<String>,
    /// Declare a rising-edge input clock using its SV name.
    #[arg(long, value_name = "SV")]
    clock: Option<String>,
    /// Declare an input reset as SV:sync-high, SV:sync-low, SV:async-high or SV:async-low.
    ///
    /// The importer checks top-module event edges, including generated blocks.
    /// You specify synchronous polarity and the roles of forwarded signals.
    #[arg(long, value_name = "SV:MODE")]
    reset: Option<String>,
    /// Give clock and reset a shared Syl Domain type parameter.
    #[arg(long, value_name = "NAME")]
    domain: Option<String>,
    /// Verify the generated files and source fingerprints without writing.
    #[arg(long)]
    pub check: bool,
}

pub(super) struct Request {
    pub module: String,
    pub cell: String,
    pub params: BTreeMap<String, i128>,
    pub ports: BTreeMap<String, String>,
    pub clock: Option<String>,
    pub reset: Option<Reset>,
    pub domain: Option<String>,
}

pub(super) struct Reset {
    pub name: String,
    pub asynchronous: bool,
    pub low: bool,
}

impl Options {
    pub(super) fn request(&self) -> Result<Request> {
        let cell = self
            .name
            .clone()
            .unwrap_or_else(|| format!("Syl_{}", self.top));
        sv_identifier(&self.top)?;
        syl_identifier(&cell)?;
        if cell == self.top {
            return Err(invalid(
                "the adapter and SV module need distinct names, choose another --name",
            ));
        }
        let params = assignments(&self.params, "--param", |s| {
            s.parse::<i128>().ok()
                .filter(|n| (i64::MIN as i128..=u64::MAX as i128).contains(n))
                .ok_or_else(|| invalid(format!("expected a decimal integer in the signed or unsigned 64-bit range, got '{s}'")))
        })?;
        let ports = assignments(&self.ports, "--port", |s| {
            syl_identifier(s)?;
            Ok(s.to_owned())
        })?;
        if let Some(clock) = &self.clock {
            sv_identifier(clock)?;
        } else if self.reset.is_some() || self.domain.is_some() {
            return Err(invalid("--reset and --domain require --clock"));
        }
        let reset = self.reset.as_deref().map(Reset::parse).transpose()?;
        if let Some(reset) = &reset
            && Some(&reset.name) == self.clock.as_ref()
        {
            return Err(invalid("--clock and --reset must refer to distinct ports"));
        }
        if let Some(domain) = &self.domain {
            syl_identifier(domain)?;
        }
        Ok(Request {
            module: self.top.clone(),
            cell,
            params,
            ports,
            clock: self.clock.clone(),
            reset,
            domain: self.domain.clone(),
        })
    }
}

impl Reset {
    fn parse(s: &str) -> Result<Self> {
        let (name, mode) = s.split_once(':').unwrap_or((s, ""));
        sv_identifier(name)?;
        if !matches!(mode, "sync-high" | "sync-low" | "async-high" | "async-low") {
            return Err(invalid(
                "expected --reset SV:MODE with mode sync-high, sync-low, async-high or async-low",
            ));
        }
        Ok(Self {
            name: name.into(),
            asynchronous: mode.starts_with("async"),
            low: mode.ends_with("low"),
        })
    }
}

fn assignments<T>(
    args: &[String],
    option: &str,
    parse: impl Fn(&str) -> Result<T>,
) -> Result<BTreeMap<String, T>> {
    let mut out = BTreeMap::new();
    for arg in args {
        let (name, value) = arg
            .split_once('=')
            .ok_or_else(|| invalid(format!("expected {option} NAME=VALUE, got '{arg}'")))?;
        sv_identifier(name)?;
        if out.insert(name.into(), parse(value)?).is_some() {
            return Err(invalid(format!("duplicate {option} for '{name}'")));
        }
    }
    Ok(out)
}

pub(super) fn sv_identifier(name: &str) -> Result<()> {
    // Verilator reports the raw logical name, including escaped keywords.
    if !syl_sv_names::is_simple_identifier(name) && !syl_sv_names::is_reserved(name) {
        return Err(invalid(format!(
            "unsupported SystemVerilog identifier '{name}'"
        )));
    }
    Ok(())
}

pub(super) fn syl_identifier(name: &str) -> Result<()> {
    if !matches!(
        Lexer::new(name).lex_all().ok().and_then(|tokens| tokens.into_iter().next()),
        Some(token) if matches!(token.kind, TokenKind::Ident(ref id) if id == name)
    ) {
        return Err(invalid(format!(
            "invalid Syl identifier '{name}', use --name or --port to rename it"
        )));
    }
    Ok(())
}
