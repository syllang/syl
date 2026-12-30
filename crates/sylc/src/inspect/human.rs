use serde::Serialize;
use std::fmt::{self, Write};
use syl_session::hardware::{
    BitRange, CombinationalPath, Crossing, Dependency, EdgeKind, FocusedInspection, Inspection,
    Instance, ParamValue, Signal, SourceLocation,
};

pub(super) fn render(report: &Inspection) -> Result<String, fmt::Error> {
    let mut out = String::new();
    writeln!(out, "Top module {}", report.top)?;
    writeln!(out, "Hierarchy ({})", report.hierarchy.len())?;
    instances(&mut out, &report.hierarchy)?;
    writeln!(out, "Signals ({})", report.signals.len())?;
    for signal in &report.signals {
        describe(&mut out, signal)?;
    }
    paths(&mut out, &report.paths, report.truncated)?;
    writeln!(out, "Clock crossings ({})", report.cdc_edges.len())?;
    crossings(&mut out, &report.cdc_edges)?;
    Ok(out)
}

pub(super) fn render_focus(report: &FocusedInspection) -> Result<String, fmt::Error> {
    let mut out = String::new();
    writeln!(out, "Top module {}", report.top)?;
    let signal = &report.signals[0];
    describe(&mut out, signal)?;
    if let Some(page) = &report.page {
        let shown = signal.drivers.len() + signal.consumers.len();
        writeln!(
            out,
            "    dependencies {shown} of {}, offset {} ({} drivers, {} consumers)",
            page.info.total, page.info.offset, page.drivers, page.consumers
        )?;
        writeln!(out, "    snapshot {}", page.info.snapshot)?;
        if let Some(cursor) = &page.info.next {
            writeln!(out, "    continue with --cursor {cursor}")?;
        }
    }
    paths(&mut out, &report.paths, report.truncated)?;
    writeln!(
        out,
        "Instance chain ({} of {})",
        report.hierarchy.len(),
        report.hierarchy_total
    )?;
    instances(&mut out, &report.hierarchy)?;
    writeln!(
        out,
        "Incident clock crossings ({} of {})",
        report.cdc_edges.len(),
        report.cdc_edges_total
    )?;
    crossings(&mut out, &report.cdc_edges)?;
    Ok(out)
}

fn instances(out: &mut String, hierarchy: &[Instance]) -> fmt::Result {
    for instance in hierarchy {
        let module = instance
            .canonical_path
            .as_deref()
            .unwrap_or(&instance.module);
        write!(
            out,
            "  {} = {} ({})",
            instance.id,
            module,
            label(instance.kind)
        )?;
        for (key, value) in &instance.parameters {
            write!(out, " {key}=")?;
            match value {
                ParamValue::Nat(number) => write!(out, "{number}")?,
                ParamValue::Bool(value) => write!(out, "{value}")?,
            }
        }
        writeln!(out, "{}", location(&instance.source))?;
        for edge in &instance.assembly {
            writeln!(
                out,
                "    {}  {}{} -> {}{}  capacity {} priority {}",
                edge.key,
                edge.src,
                location(&edge.offer),
                edge.dst,
                location(&edge.request),
                edge.capacity,
                edge.priority,
            )?;
            for reason in &edge.rejected {
                writeln!(out, "      rejected {reason}")?;
            }
        }
    }
    Ok(())
}

fn paths(out: &mut String, paths: &[CombinationalPath], truncated: bool) -> fmt::Result {
    if !paths.is_empty() {
        writeln!(out, "Combinational paths ({})", paths.len())?;
        for path in paths {
            let trace = path
                .signals
                .iter()
                .zip(&path.bits)
                .map(|(name, bits)| format!("{name}{}", selection(*bits)))
                .collect::<Vec<_>>()
                .join(" -> ");
            writeln!(
                out,
                "  {} {trace} ({})",
                label(path.direction),
                label(path.stop)
            )?;
        }
    }
    if truncated {
        writeln!(
            out,
            "  Path enumeration truncated by a depth, count or work limit."
        )?;
    }
    Ok(())
}

fn crossings(out: &mut String, edges: &[Crossing]) -> fmt::Result {
    for edge in edges {
        writeln!(
            out,
            "  {} ({}) -> {} ({}) [{} / {}]{}",
            edge.from,
            edge.source_clock.as_deref().unwrap_or("unknown"),
            edge.to,
            edge.destination_clock,
            label(edge.kind),
            label(edge.evidence),
            location(&edge.source)
        )?;
    }
    Ok(())
}

fn describe(out: &mut String, signal: &Signal) -> fmt::Result {
    write!(
        out,
        "  {} ({}, {} bit",
        signal.id,
        label(signal.kind),
        signal.width
    )?;
    if signal.width != 1 {
        out.push('s');
    }
    if let Some(depth) = signal.depth {
        write!(out, ", depth {depth}")?;
    }
    if signal.is_clock {
        out.push_str(", clock");
    }
    if let Some(domain) = &signal.domain {
        write!(out, ", domain {domain}")?;
    }
    writeln!(out, "){}", location(&signal.source))?;
    let mut clocks = signal.clocks.iter().map(String::as_str).collect::<Vec<_>>();
    if signal.unknown_clock {
        clocks.push("unknown");
    }
    if !clocks.is_empty() {
        writeln!(out, "    clocks {}", clocks.join(", "))?;
    }
    if let Some(reset) = &signal.reset {
        writeln!(
            out,
            "    reset {} ({} {})",
            reset.signal,
            label(reset.mode),
            label(reset.polarity)
        )?;
    }
    match signal.latency.cycles {
        Some(cycles) => writeln!(
            out,
            "    structural latency {cycles} cycle{}",
            if cycles == 1 { "" } else { "s" }
        )?,
        None => writeln!(
            out,
            "    structural latency unknown ({})",
            signal.latency.reason.map(label).unwrap_or_default()
        )?,
    }
    for edge in &signal.drivers {
        dependency(out, "driver", edge)?;
    }
    for edge in &signal.consumers {
        dependency(out, "consumer", edge)?;
    }
    Ok(())
}

fn dependency(out: &mut String, direction: &str, edge: &Dependency) -> fmt::Result {
    let other = edge.signal.as_deref().unwrap_or(match edge.kind {
        EdgeKind::Extern => "opaque port",
        EdgeKind::MemoryInit => "initial contents",
        EdgeKind::Assertion | EdgeKind::Log => "observation",
        _ => "constant",
    });
    writeln!(
        out,
        "    {direction} {} {other}{} ({} / {}){}",
        selection(edge.bits),
        edge.related_bits.map(selection).unwrap_or_default(),
        label(edge.kind),
        label(edge.role),
        location(&edge.source)
    )
}

fn selection(range: BitRange) -> String {
    if range.dynamic {
        format!("[{}:{}?]", range.high, range.low)
    } else if range.high == range.low {
        format!("[{}]", range.low)
    } else {
        format!("[{}:{}]", range.high, range.low)
    }
}

fn location(source: &Option<SourceLocation>) -> String {
    source.as_ref().map_or_else(String::new, |site| {
        let start = site.range.start;
        format!(" @ {}:{}:{}", site.uri, start.line + 1, start.character + 1)
    })
}

// The serialized variant name is the same one used by JSON clients.
fn label(kind: impl Serialize) -> String {
    match serde_json::to_value(kind) {
        Ok(serde_json::Value::String(name)) => name.replace('_', " "),
        _ => "unknown".to_owned(),
    }
}
