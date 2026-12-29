use super::Sample;
use crate::{Bits, Failure, Result, error::protocol};
use serde::Deserialize;
use serde_json::Value;
use std::collections::BTreeSet;

/// One nonterminal diagnostic produced by the design during a step.
#[derive(Debug, Clone, Eq, PartialEq, Deserialize)]
pub struct Warning {
    /// Stable warning code.
    pub code: String,
    /// Symbol or selection that triggered this warning.
    pub path: String,
    /// Cycle reported by the reference simulator.
    pub cycle: u64,
    /// Diagnostic emitted by the simulator.
    pub message: String,
    /// Source location when available.
    pub location: Option<Value>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub(super) struct Messages {
    pub logs: Vec<String>,
    pub logs_truncated: bool,
    pub warnings: Vec<Warning>,
    pub warnings_truncated: bool,
}

/// Direction relative to the selected top.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Direction {
    /// Input.
    In,
    /// Output.
    Out,
    /// Bidirectional pin.
    InOut,
}

/// Active reset level.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Polarity {
    /// Active-high.
    High,
    /// Active-low.
    Low,
}

/// Metadata supplied in the simulator greeting.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Port {
    /// Physical port name accepted by `drive`.
    pub name: String,
    /// Concrete width after specialization.
    pub width: u32,
    /// Input, output, or bidirectional.
    pub direction: Direction,
    /// Whether this port can be pulsed by a clock request.
    pub clock: bool,
    /// The active level of a reset input.
    pub reset: Option<Polarity>,
}

/// A signal resolved within this concrete hierarchy.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Signal {
    /// Fully qualified Syl path, including the top-level name.
    pub path: String,
    /// Signal category when supplied by the tool.
    pub kind: Option<String>,
    /// Source URI and range when the signal can be linked to a declaration.
    pub source: Option<Value>,
    /// Width after specialization.
    pub width: u32,
}

pub(super) fn ready(hello: &Value) -> Result<(String, Vec<Port>)> {
    if hello["schema_version"] != 1 || hello["event"] != "ready" {
        return Err(protocol("expected an interactive v1 greeting"));
    }
    for key in ["source_sha256", "memory_sha256"] {
        if !hello[key].as_str().is_some_and(|digest| {
            digest.len() == 64
                && digest
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        }) {
            return Err(protocol(format!("invalid {key} in greeting")));
        }
    }
    let top = hello["top"]
        .as_str()
        .filter(|v| !v.is_empty())
        .ok_or_else(|| protocol("missing top"))?;
    let ports: Vec<Port> = serde_json::from_value(hello["ports"].clone()).map_err(protocol)?;
    let mut names = BTreeSet::new();
    for port in &ports {
        if port.name.is_empty() || port.width == 0 || !names.insert(&port.name) {
            return Err(protocol("invalid or duplicate port in greeting"));
        }
    }
    Ok((top.to_owned(), ports))
}

fn text<'a>(object: &'a Value, key: &str) -> Result<&'a str> {
    object[key]
        .as_str()
        .ok_or_else(|| protocol(format!("expected {key} in error response")))
}

pub(super) fn failure(msg: &Value) -> Result<Failure> {
    let err = &msg["error"];
    let path = err["path"].as_str().map(str::to_owned);
    Ok(Failure {
        terminal: msg["terminal"]
            .as_bool()
            .ok_or_else(|| protocol("missing terminal flag"))?,
        step: msg["step"]
            .as_u64()
            .ok_or_else(|| protocol("missing step"))?,
        cycle: msg["cycle"]
            .as_u64()
            .ok_or_else(|| protocol("missing cycle"))?,
        phase: text(err, "phase")?.to_owned(),
        attempted_cycle: err["attempted_cycle"].as_u64(),
        message: text(err, "message")?.to_owned(),
        code: text(err, "code")?.to_owned(),
        path,
        expected: err["expected"].as_str().map(str::to_owned),
        actual: err["actual"].as_str().map(str::to_owned),
        details: err.clone(),
    })
}

fn sample(msg: Value, req: &Value, previous: (u64, u64)) -> Result<Sample> {
    let sample: Sample = serde_json::from_value(msg).map_err(protocol)?;
    let count = if req["op"] == "peek" {
        0
    } else {
        req["repeat"].as_u64().unwrap_or(1)
    };
    let pulses = if req["clocks"]
        .as_array()
        .is_some_and(|names| !names.is_empty())
    {
        count
    } else {
        0
    };
    let read = req["read"]
        .as_array()
        .map_or(&[][..], |items| items.as_slice());
    if Some(sample.step) != previous.0.checked_add(count)
        || Some(sample.cycle) != previous.1.checked_add(pulses)
        || read.len() != sample.values.len()
        || read
            .iter()
            .any(|key| !key.as_str().is_some_and(|k| sample.values.contains_key(k)))
    {
        return Err(protocol("unexpected step, cycle, or signal set"));
    }
    Ok(sample)
}

fn signals(mut msg: Value, req: &Value) -> Result<Reply> {
    let signals: Vec<Signal> = serde_json::from_value(msg["signals"].take()).map_err(protocol)?;
    if signals.iter().any(|s| s.path.is_empty() || s.width == 0) {
        return Err(protocol("invalid signal metadata"));
    }
    if req["op"] == "describe" {
        let expected = req["paths"]
            .as_array()
            .ok_or_else(|| protocol("missing paths"))?;
        if signals.len() != expected.len() {
            return Err(protocol("wrong number of signal descriptions"));
        }
        return Ok(Reply::Signals(signals, None));
    }
    let count = signals.len() as u64;
    if count > req["limit"].as_u64().unwrap_or(128) {
        return Err(protocol("signal page exceeded the requested limit"));
    }
    let offset = req["offset"].as_u64().unwrap_or(0);
    let next = match msg.get("next_offset") {
        Some(Value::Null) => None,
        Some(value)
            if count != 0
                && value
                    .as_u64()
                    .is_some_and(|n| offset.checked_add(count) == Some(n)) =>
        {
            value.as_u64()
        }
        _ => return Err(protocol("invalid signal pagination offset")),
    };
    Ok(Reply::Signals(signals, next))
}

fn memory(msg: Value, req: &Value, previous: (u64, u64), top: &str) -> Result<Reply> {
    #[derive(Deserialize)]
    struct Memory {
        step: u64,
        cycle: u64,
        path: String,
        canonical_path: String,
        width: usize,
        depth: usize,
        address: usize,
        words: Vec<Bits>,
    }
    let m: Memory = serde_json::from_value(msg).map_err(protocol)?;
    let path = req["path"]
        .as_str()
        .ok_or_else(|| protocol("missing memory path"))?;
    let relative = m
        .path
        .strip_prefix(top)
        .and_then(|p| p.strip_prefix('.'))
        .ok_or_else(|| protocol("missing top prefix in memory path"))?;
    // The server resolves canonical module aliases and returns the path
    // under the selected root. Only the server knows all equivalent roots.
    let n = m.words.len();
    if (m.step, m.cycle) != previous
        || (path != relative && path != m.path && path != m.canonical_path)
        || req["address"] != m.address
        || !(1..=256).contains(&n)
        || req["count"].as_u64().unwrap_or(1) != n as u64
        || m.address.checked_add(n).is_none_or(|end| end > m.depth)
        || m.width.saturating_mul(n) > 8 * 1024 * 1024
        || m.words.iter().any(|w| w.width() != m.width)
    {
        return Err(protocol("inconsistent memory observation"));
    }
    Ok(Reply::Memory(m.words))
}

pub(super) enum Reply {
    Sample(Sample),
    Memory(Vec<Bits>),
    Signals(Vec<Signal>, Option<u64>),
}

pub(super) fn parse(msg: Value, req: &Value, previous: (u64, u64), top: &str) -> Result<Reply> {
    match req["op"].as_str() {
        Some("step" | "peek") => sample(msg, req, previous).map(Reply::Sample),
        Some("signals" | "describe") => signals(msg, req),
        Some("memory") => memory(msg, req, previous, top),
        _ => Err(protocol("unexpected simulator operation")),
    }
}
