mod batch;
mod models;
use crate::{
    cli::SimArgs,
    cli_error,
    output::{Destination, OutputError, write_stdout_line},
};
pub(crate) use models::ModelOptions;
use serde::Deserialize;
use std::{
    cell::Cell,
    collections::BTreeMap,
    fs::{self, File},
    io::BufWriter,
    path::Path,
};
use syl_sim::*;
use syl_span::{Diagnostic, Span};
type Result<T> = std::result::Result<T, Box<Diagnostic>>;

fn error(message: impl ToString) -> Box<Diagnostic> {
    cli_error("E_SIM", message.to_string())
}
fn located(span: Span, message: impl ToString) -> Box<Diagnostic> {
    Box::new(
        Diagnostic::new(span, message.to_string())
            .with_code("E_SIM")
            .with_source("sylc"),
    )
}
pub(super) fn design_error(e: SimError) -> Box<Diagnostic> {
    match &e {
        SimError::CombinationalCycle { span, .. } => located(*span, e),
        _ => error(e),
    }
}
fn runtime(e: RuntimeError) -> Box<Diagnostic> {
    match &e {
        RuntimeError::Assertion(f) => located(f.span, e),
        RuntimeError::UniqueOverlap(v) => located(v.span, e),
        _ => error(e),
    }
}
/// Apply the overlays in command-line order, retaining every image as a protected input.
pub(super) fn apply_memory_overlays<'a>(
    design: &mut SimDesign,
    overlays: &'a [String],
) -> Result<Vec<&'a Path>> {
    let mut images = Vec::with_capacity(overlays.len());
    for spec in overlays {
        let (path, file) = spec
            .split_once('=')
            .ok_or_else(|| error(format!("expected --mem-init MEMORY=FILE, got {spec}")))?;
        let hex =
            fs::read_to_string(file).map_err(|e| error(format!("cannot read {file}: {e}")))?;
        design.load_memory_hex(path, &hex).map_err(design_error)?;
        images.push(Path::new(file));
    }
    Ok(images)
}
pub(super) fn parameters(args: &[String]) -> Result<BTreeMap<String, ParamValue>> {
    let mut out = BTreeMap::new();
    for p in args {
        let (k, v) = p
            .split_once('=')
            .ok_or_else(|| error(format!("expected --param K=V, got {p}")))?;
        let value = match v {
            "true" => ParamValue::Bool(true),
            "false" => ParamValue::Bool(false),
            _ => ParamValue::Nat(
                v.parse()
                    .map_err(|_| error(format!("invalid parameter {p}")))?,
            ),
        };
        if out.insert(k.to_owned(), value).is_some() {
            return Err(error(format!("duplicate parameter {k}")));
        }
    }
    Ok(out)
}
#[derive(Deserialize)]
#[serde(untagged)]
enum Literal {
    UInt(u64),
    Bool(bool),
    Bits(String),
}
impl Literal {
    fn value(&self, width: u32) -> Result<Value> {
        Ok(match self {
            Self::UInt(n) => Value::from_u64(width, *n),
            Self::Bool(b) => Value::from_u64(width, u64::from(*b)),
            Self::Bits(s) => s.parse::<Value>().map_err(error)?.resized(width),
        })
    }
}
#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Step {
    drive: BTreeMap<String, Literal>,
    clocks: Vec<String>,
    expect: BTreeMap<String, Literal>,
}

struct Waves {
    models: models::Models,
    writer: Option<VcdWriter<BufWriter<File>>>,
    time: u64,
}
impl Waves {
    fn drive(&mut self, sim: &mut Simulator, id: SignalId, value: Value) -> Result<()> {
        self.models.driven(id, &value);
        sim.drive(id, value).map_err(runtime)
    }
    fn sample(&mut self, sim: &Simulator, step: u64, phase: &'static str) -> Result<()> {
        if let Some(w) = &mut self.writer {
            w.sample(self.time, sim).map_err(error)?;
        }
        let sample = models::Sample {
            step,
            phase,
            cycle: sim.cycle(),
            time: self.time,
        };
        if let Err(failure) = self.models.compare(sim, sample) {
            // Preserve the first differing sample for waveform inspection.
            if let Some(writer) = self.writer.take() {
                writer.finish().map_err(error)?;
            }
            return Err(failure);
        }
        self.time += 1;
        Ok(())
    }
    fn pulse(&mut self, sim: &mut Simulator, clocks: &[DomainId], step: u64) -> Result<()> {
        sim.eval_comb().map_err(runtime)?;
        self.sample(sim, step, "drive")?;
        if !clocks.is_empty() {
            let edges = [ClockEvent::Rising, ClockEvent::Falling];
            for (phase, edge) in ["rising", "falling"].into_iter().zip(edges) {
                let group = clocks.iter().copied().map(edge).collect::<Vec<_>>();
                sim.step_clocks(&group).map_err(runtime)?;
                self.sample(sim, step, phase)?;
            }
        }
        Ok(())
    }
}

pub(super) fn run<'a>(
    snapshot: &syl_session::AnalysisSnapshot,
    design: &SimDesign,
    args: &SimArgs,
    protected: impl Iterator<Item = &'a Path>,
    diagnostics: &mut Vec<Diagnostic>,
) -> Result<()> {
    let bindings = models::Bindings::resolve(design, &args.models)?;
    let mut protected: Vec<_> = protected.collect();
    protected.extend(bindings.paths());
    if batch::run(snapshot, design, args, &protected, diagnostics)? {
        return Ok(());
    }
    // The simulator's log callback cannot return an error. Keep the first
    // failed write and surface it immediately after the current pulse.
    let log_error = Cell::new(None);
    let mut sim = Simulator::new(design);
    sim.set_log_sink(|line| {
        log_error.set(log_error.take().or_else(|| write_stdout_line(line).err()));
    });
    sim.strict_unique = args.strict_unique;
    let steps = args
        .stimulus
        .as_ref()
        .map(|path| {
            let bytes = fs::read(path).map_err(|e| error(format!("{}: {e}", path.display())))?;
            serde_json::from_slice::<Vec<Step>>(&bytes)
                .map_err(|e| error(format!("{}: {e}", path.display())))
        })
        .transpose()?;
    let destination = args
        .vcd
        .as_deref()
        .map(|path| wave_destination(path, &protected))
        .transpose()?;
    let mut check_logs = |result: Result<()>| {
        if let Some(error) = log_error.take() {
            if result.is_ok() {
                return Err(error);
            }
            // Retain both diagnostics when a model or assertion also failed.
            diagnostics.push(*error);
        }
        result
    };
    let top_input = |id| {
        design
            .top_ports()
            .iter()
            .any(|p| p.signal == id && p.direction != HwDirection::Out)
    };
    let mut clocks = Vec::new();
    for p in design
        .top_ports()
        .iter()
        .filter(|p| p.direction != HwDirection::Out)
    {
        if let Ok(id) = sim.clock(&p.name) {
            sim.drive(p.signal, Value::zero(1)).map_err(runtime)?;
            clocks.push(id);
        }
    }
    if steps.is_none()
        && args.cycles > 0
        && clocks.is_empty()
        && let Some(c) = design.clocks.first()
    {
        return Err(located(
            design.signal(c.signal).source.span(),
            "automatic stepping requires a top clock input; use --stimulus to drive the derived clock inputs",
        ));
    }
    let models = bindings.launch(&mut sim)?;
    let writer = destination
        .map(|destination| {
            let f = destination.open().map_err(error)?;
            let output = crate::trace::with_provenance(BufWriter::new(f), snapshot, design)
                .map_err(error)?;
            VcdWriter::new(output, design).map_err(error)
        })
        .transpose()?;
    let mut waves = Waves {
        writer,
        time: 0,
        models,
    };
    let check = |sim: &Simulator| -> Result<()> {
        if args.fail_on_x
            && let Some(p) = design
                .top_ports()
                .iter()
                .find(|p| p.direction != HwDirection::In && !sim.read(p.signal).is_known())
        {
            return Err(located(
                design.signal(p.signal).source.span(),
                format!(
                    "cycle {}: unknown output {}={}",
                    sim.cycle(),
                    p.name,
                    sim.read(p.signal)
                ),
            ));
        }
        Ok(())
    };
    if let Some(steps) = steps {
        if steps.is_empty() {
            check_logs(waves.pulse(&mut sim, &[], 0))?;
            check(&sim)?
        }
        for (i, step) in steps.into_iter().enumerate() {
            for (name, literal) in step.drive {
                let id = sim.port(&name).map_err(runtime)?;
                if sim.clock(&name).is_ok() {
                    return Err(error(format!("step {i}: use clocks to pulse {name}")));
                }
                waves.drive(&mut sim, id, literal.value(design.signal(id).width)?)?;
            }
            let clocks = step
                .clocks
                .iter()
                .map(|n| sim.clock(n))
                .collect::<std::result::Result<Vec<_>, _>>()
                .map_err(runtime)?;
            check_logs(waves.pulse(&mut sim, &clocks, i as u64))?;
            for (name, literal) in step.expect {
                let id = sim.port(&name).map_err(runtime)?;
                let expected = literal.value(design.signal(id).width)?;
                if sim.read(id) != &expected {
                    return Err(located(
                        design.signal(id).source.span(),
                        format!(
                            "step {i}, {}.{name}: expected {expected}, observed {}",
                            args.top,
                            sim.read(id)
                        ),
                    ));
                }
            }
            check(&sim)?;
        }
    } else {
        for p in design
            .top_ports()
            .iter()
            .filter(|p| p.direction != HwDirection::Out)
        {
            waves.drive(
                &mut sim,
                p.signal,
                Value::zero(design.signal(p.signal).width),
            )?;
        }
        for i in 0..args.cycles {
            for r in design.resets.iter().filter(|r| top_input(r.signal)) {
                let high = (i == 0) == (r.polarity == HwResetPolarity::ActiveHigh);
                waves.drive(&mut sim, r.signal, Value::from_u64(1, high.into()))?;
            }
            check_logs(waves.pulse(&mut sim, &clocks, i))?;
            check(&sim)?;
        }
        if args.cycles == 0 {
            check_logs(waves.pulse(&mut sim, &[], 0))?;
            check(&sim)?
        }
    }
    if let Some(writer) = waves.writer {
        writer.finish().map_err(error)?;
    }
    waves.models.finish(design)?;
    for warning in &sim.unique_violations {
        diagnostics.push(
            Diagnostic::new(warning.span, warning.to_string())
                .with_code("W_SIM_UNIQUE")
                .with_severity(syl_span::DiagnosticSeverity::Warning)
                .with_source("sylc"),
        );
    }
    if args.models.reference_model.is_some() {
        write_stdout_line(format_args!("reference samples={}", waves.time))?;
    }
    write_stdout_line(format_args!("{} cycles={}", args.top, sim.cycle()))?;
    for p in design
        .top_ports()
        .iter()
        .filter(|p| p.direction != HwDirection::In)
    {
        write_stdout_line(format_args!("{}={}", p.name, sim.read(p.signal)))?;
    }
    Ok(())
}

fn wave_destination(path: &Path, protected: &[&Path]) -> Result<Destination> {
    Destination::plan(path, protected.iter().copied()).map_err(|err| match err {
        OutputError::Input(input) => error(format!(
            "VCD destination {} refers to input {}",
            path.display(),
            input.display()
        )),
        _ => error(err),
    })
}
