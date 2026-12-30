//! A finite package language. No expressions, discovery, environment interpolation or callbacks.
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap as Map,
    fs,
    path::{Path, PathBuf},
};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum Host {
    V0,
    P0,
    Dma,
}
impl Host {
    pub fn names(&self) -> (&'static str, &'static str) {
        match self {
            Self::V0 => ("Bv0", "v0"),
            Self::P0 => ("Bp0", "p0"),
            Self::Dma => ("Bdma", "d"),
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum Protocol {
    Map,
    Pipe,
    Freeze,
    Commit,
    Client,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Op {
    pub mask: u32,
    pub value: u32,
    pub operands: u8,
    pub effect: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Unit {
    pub protocol: Protocol,
    pub circuit: String,
    pub latency: u8,
    pub wait: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Offer {
    pub role: String,
    pub capacity: u8,
    pub latency: u8,
    pub sharing: String,
    pub priority: u8,
    pub domain: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Install {
    pub op: String,
    pub unit: String,
    pub slot: String,
}
#[derive(Debug, Default, Serialize)]
pub struct Spec {
    pub host: Option<Host>,
    pub packages: Map<String, String>,
    pub ops: Map<String, Op>,
    pub units: Map<String, Unit>,
    pub offers: Map<String, Offer>,
    pub installs: Map<String, Install>,
    pub after: Map<String, String>,
}
#[derive(Debug, Clone, Serialize)]
pub struct Span {
    pub file: String,
    pub line: usize,
    pub column: usize,
    pub bytes: usize,
}
impl std::fmt::Display for Span {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}:{}:{}", self.file, self.line, self.column)
    }
}

#[derive(Debug, Default)]
pub struct Input {
    pub base: PathBuf,
    pub lab: PathBuf,
    pub spec: Spec,
    pub defs: Map<String, Span>,
    pub refs: Map<String, Vec<Span>>,
    pub texts: Map<String, String>,
    pub sources: Map<String, String>,
}

pub fn ident(s: &str) -> bool {
    s.starts_with(|c: char| c.is_ascii_alphabetic())
        && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}
fn safe_path(s: &str, ext: &str) -> bool {
    s.strip_suffix(ext).is_some_and(|p| p.split('/').all(ident))
}

impl Input {
    pub fn read(profile: &Path) -> Result<Self> {
        let path = profile
            .canonicalize()
            .with_context(|| profile.display().to_string())?;
        let base = path.parent().context("expected a file")?.to_owned();
        let lab = std::env::var_os("CPU_LAB")
            .map(PathBuf::from)
            .unwrap_or_else(|| base.join("../.."));
        let mut i = Self {
            base,
            lab,
            ..Self::default()
        };
        let name = path
            .file_name()
            .and_then(|s| s.to_str())
            .context("invalid profile path")?;
        ensure!(name.ends_with(".profile"), "expected .profile");
        i.parse(name, None)?;
        ensure!(i.spec.host.is_some(), "{name}: missing host");
        for (pkg, version) in i.spec.packages.clone() {
            i.parse(&format!("{pkg}.pkg"), Some((&pkg, &version)))?;
        }
        for (key, refs) in &i.refs {
            ensure!(i.defs.contains_key(key), "{}: undefined {key}", refs[0]);
        }
        Ok(i)
    }
    fn parse(&mut self, file: &str, package: Option<(&str, &str)>) -> Result<()> {
        let path = self.base.join(file);
        let text = fs::read_to_string(&path).with_context(|| path.display().to_string())?;
        let mut header = false;
        ensure!(text.len() <= 1024 * 1024, "{file}: manifest exceeds 1 MiB");
        for (line_idx, line) in text.lines().enumerate() {
            let raw = line.split('#').next().unwrap();
            let words = raw.split_whitespace().collect::<Vec<_>>();
            if words.is_empty() {
                continue;
            }
            let span = |n: usize| Span {
                file: file.into(),
                line: line_idx + 1,
                column: words[n].as_ptr() as usize - raw.as_ptr() as usize + 1,
                bytes: words[n].len(),
            };
            let at = span(0);
            let mut define = |key: &str| -> Result<()> {
                if let Some(prev) = self.defs.insert(key.into(), span(1)) {
                    bail!("{at}: duplicate {key}, previous definition {prev}");
                }
                Ok(())
            };
            let mut reference = |n| {
                self.refs
                    .entry(String::from(words[n]))
                    .or_default()
                    .push(span(n));
            };
            let nat = |s: &str| {
                s.parse::<u8>()
                    .with_context(|| format!("{at}: expected constant u8, found {s}"))
            };
            let hex = |s: &str| {
                u32::from_str_radix(s, 16).with_context(|| format!("{at}: invalid hex {s}"))
            };
            let local = |key: &str| {
                package.is_some_and(|(pkg, _)| {
                    key.split_once('.')
                        .is_some_and(|(p, n)| p == pkg && ident(n))
                })
            };
            match words.as_slice() {
                ["host", h] if package.is_none() => {
                    define("@host")?;
                    self.spec.host = Some(match *h {
                        "V0" => Host::V0,
                        "P0" => Host::P0,
                        "Dma" => Host::Dma,
                        _ => bail!("{at}: unknown host"),
                    });
                }
                ["use", p, v] if package.is_none() && ident(p) => {
                    define(&format!("@{p}"))?;
                    self.spec.packages.insert(p.to_string(), v.to_string());
                }
                ["package", p, v] if package.is_some() => {
                    ensure!(
                        !header && package == Some((p, v)),
                        "{at}: duplicate or mismatched package, expected {:?} from {}",
                        package,
                        self.defs[&format!("@{}", package.unwrap().0)]
                    );
                    header = true;
                }
                ["source", s] if package.is_some() && safe_path(s, ".syl") => {
                    define(s)?;
                    let path = self.lab.join(s);
                    self.sources.insert(
                        s.to_string(),
                        fs::read_to_string(&path)
                            .with_context(|| format!("{at}: {}", path.display()))?,
                    );
                }
                ["op", id, mask, value, reads, effect] if local(id) => {
                    define(id)?;
                    self.spec.ops.insert(
                        id.to_string(),
                        Op {
                            mask: hex(mask)?,
                            value: hex(value)?,
                            operands: nat(reads)?,
                            effect: effect.to_string(),
                        },
                    );
                }
                ["unit", id, proto, circuit, latency, wait]
                    if local(id) && circuit.split('.').all(ident) =>
                {
                    define(id)?;
                    let protocol = match *proto {
                        "map" => Protocol::Map,
                        "pipe" => Protocol::Pipe,
                        "freeze" => Protocol::Freeze,
                        "commit" => Protocol::Commit,
                        "client" => Protocol::Client,
                        _ => bail!("{at}: unknown protocol"),
                    };
                    ensure!(
                        matches!(*wait, "wait" | "fixed"),
                        "{at}: expected wait or fixed"
                    );
                    self.spec.units.insert(
                        id.to_string(),
                        Unit {
                            protocol,
                            circuit: circuit.to_string(),
                            latency: nat(latency)?,
                            wait: *wait == "wait",
                        },
                    );
                }
                [
                    "offer",
                    id,
                    role,
                    capacity,
                    latency,
                    sharing,
                    priority,
                    rest @ ..,
                ] if package.is_none() && ident(id) && rest.len() <= 1 => {
                    define(id)?;
                    self.spec.offers.insert(
                        id.to_string(),
                        Offer {
                            role: role.to_string(),
                            capacity: nat(capacity)?,
                            latency: nat(latency)?,
                            sharing: sharing.to_string(),
                            priority: nat(priority)?,
                            domain: rest.first().unwrap_or(&"sync").to_string(),
                        },
                    );
                }
                ["install", id, op, unit, slot] if package.is_none() && ident(id) => {
                    define(id)?;
                    reference(2);
                    reference(3);
                    self.spec.installs.insert(
                        id.to_string(),
                        Install {
                            op: op.to_string(),
                            unit: unit.to_string(),
                            slot: slot.to_string(),
                        },
                    );
                }
                ["after", a, b] if package.is_none() => {
                    reference(1);
                    reference(2);
                    ensure!(
                        self.spec
                            .after
                            .insert(a.to_string(), b.to_string())
                            .is_none(),
                        "{at}: duplicate dependency"
                    );
                }
                _ => bail!("{at}: illegal declaration in this scope: {raw}"),
            }
        }
        ensure!(
            package.is_none() || header,
            "{file}: missing package identity"
        );
        self.texts.insert(file.into(), text);
        Ok(())
    }
    pub fn at(&self, key: &str) -> &Span {
        &self.defs[key]
    }
}
