//! Independent T11 experiment. See README.md for measurement boundaries.
mod array;
mod cpu;
mod cuda;
#[cfg(test)]
#[path = "tests/mutation_test.rs"]
mod mutation_test;

use std::{
    env, fs,
    io::{BufWriter, Write},
    path::Path,
    process::ExitCode,
    time::Instant,
};

use serde::Serialize;
use serde_json::{Value as Json, json};
use sha2::{Digest, Sha256};
use syl_session::{AnalysisHost, ProjectConfig, instance::{Instance, InstanceMode}};
use syl_sim::{FastProgram, HwDirection, SignalId, SimDesign, Value, batch_stimulus_word};
use syl_span::DiagnosticSeverity;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
const FIXTURE: &str = include_str!("probe.syl");
const DATA_MASK: u64 = (1 << 48) - 1;
const DEFAULT_SEED: u64 = 20261231;

fn ns(start: Instant) -> u64 {
    u64::try_from(start.elapsed().as_nanos()).expect("elapsed time exceeds u64")
}

#[derive(Default, Serialize)]
struct Metrics {
    input_ns: u64,
    step_ns: u64,
    output_ns: u64,
    wall_ns: u64,
}

struct Ports {
    reset: SignalId,
    data: SignalId,
    outputs: [SignalId; 2],
}

impl Ports {
    fn bind(d: &SimDesign) -> Result<Self> {
        let ports = d.top_ports();
        let names = ["clk", "rst", "data", "observed", "marker"];
        let widths = [1, 1, 48, 48, 1];
        if ports.len() != names.len()
            || ports.iter().zip(names).zip(widths).enumerate().any(|(i, ((p, name), width))| {
                p.name != name || d.signal(p.signal).width != width
                    || p.direction != if i < 3 { HwDirection::In } else { HwDirection::Out }
            })
            || d.clocks.len() != 1 || d.clocks[0].signal != ports[0].signal
            || d.resets.len() != 1 || d.resets[0].signal != ports[1].signal
            || d.resets[0].polarity != syl_sim::HwResetPolarity::ActiveHigh
        {
            return Err("unexpected BatchProbe physical port order, clock or reset".into());
        }
        Ok(Self { reset: ports[1].signal, data: ports[2].signal, outputs: [ports[3].signal, ports[4].signal] })
    }
}

fn payload(seed: u64, lane: usize, edge: usize) -> u64 {
    // Physical clock and reset each claim a limb before data, as in CUDA drive.
    batch_stimulus_word(seed, lane, edge as u64, 2, 0) & DATA_MASK
}

struct Stimulus {
    batch: usize,
    cycles: usize,
    words: Vec<u64>,
    values: Vec<Value>,
    asserted: Value,
    deasserted: Value,
}

struct Row<'a> {
    reset: &'a Value,
    values: &'a [Value],
    words: &'a [u64],
}

impl Stimulus {
    fn new(batch: usize, cycles: usize, seed: u64) -> Self {
        let words: Vec<_> = (1..=cycles)
            .flat_map(|edge| (0..batch).map(move |lane| payload(seed, lane, edge)))
            .collect();
        let values = words.iter().map(|&v| Value::from_u64(48, v)).collect();
        Self {
            batch, cycles, words, values, asserted: Value::from_u64(1, 1), deasserted: Value::zero(1),
        }
    }

    fn row(&self, cycle: usize) -> Row<'_> {
        let range = cycle * self.batch..(cycle + 1) * self.batch;
        Row {
            reset: if cycle == 0 { &self.asserted } else { &self.deasserted },
            values: &self.values[range.clone()],
            words: &self.words[range],
        }
    }
}

#[derive(Clone, Copy, Default)]
struct Sample {
    words: [u64; 2],
    available_ns: u64,
}

struct Trace {
    batch: usize,
    samples: Vec<Sample>,
    started: Instant,
}

impl Trace {
    fn new(batch: usize, cycles: usize, started: Instant) -> Self {
        Self { batch, samples: vec![Sample::default(); batch * cycles], started }
    }

    fn put(&mut self, detail: bool, cycle: usize, lane: usize, words: [u64; 2], available_ns: u64) {
        let edge = if detail { cycle } else { 0 };
        self.samples[edge * self.batch + lane] = Sample { words, available_ns };
    }

    fn final_words(&self) -> impl Iterator<Item = [u64; 2]> + '_ {
        self.samples[self.samples.len() - self.batch..].iter().map(|s| s.words)
    }

    fn digest(&self) -> u64 {
        self.final_words().enumerate().fold(0u64, |sum, (lane, words)| {
            sum.wrapping_add(words.into_iter().enumerate().fold(0u64, |total, (word, value)| {
                let index = word * self.batch + lane;
                total.wrapping_add(value.wrapping_mul((2 * index + 1) as u64))
            }))
        })
    }
}

fn known(words: [Option<u64>; 2]) -> Result<[u64; 2]> {
    match words {
        [Some(data), Some(marker)] => Ok([data, marker]),
        _ => Err("non-binary output in two-state runner".into()),
    }
}

#[derive(Serialize)]
struct Probe {
    lane: usize,
    edge: usize,
    trigger: u64,
}

fn probes(batches: &[usize], cycles: usize, seed: u64) -> Vec<Probe> {
    std::iter::once(0).chain(batches.iter().skip(1).map(|batch| batch - 1))
        .enumerate()
        .map(|(index, lane)| {
            let edge = 2 + index * (cycles - 2) / (batches.len() - 1);
            Probe { lane, edge, trigger: payload(seed, lane, edge) }
        })
        .collect()
}

fn source(out: &Path, kind: &str, contents: &str) -> Result<(SimDesign, Json)> {
    let dir = out.join(kind);
    fs::create_dir(&dir)?;
    let path = dir.join("probe.syl");
    fs::write(&path, contents)?;
    let start = Instant::now();
    let config = ProjectConfig::new().with_workspace_root(dir);
    let mut host = AnalysisHost::with_config(config);
    let snapshot = host.load(&[path])?;
    for d in snapshot.diagnostics().iter().chain(&snapshot.semantic_diagnostics()) {
        if d.severity == DiagnosticSeverity::Error {
            return Err(d.to_string().into());
        }
    }
    let instance = Instance::resolve(&snapshot, None, "BatchProbe", &Default::default(), InstanceMode::Concrete)?;
    let design = SimDesign::from_hwir(
        snapshot.hwir().ok_or("missing HWIR")?, instance.module(), instance.parameters(),
    )?;
    let lower_ns = ns(start);
    Ok((design, json!({
        "kind": "source", "variant": kind, "load_lower_ns": lower_ns,
        "sha256": format!("{:x}", Sha256::digest(contents.as_bytes()))
    })))
}

fn record(log: &mut impl Write, row: &Json) -> Result<()> {
    serde_json::to_writer(&mut *log, row)?;
    writeln!(log)?;
    log.flush()?;
    Ok(())
}

fn mismatch(edge: usize, lane: usize, expected: [u64; 2], found: Sample, detected_ns: u64) -> Json {
    let port = if expected[0] == found.words[0] { "marker" } else { "observed" };
    json!({"lane": lane, "edge": edge, "port": port, "expected": expected,
           "actual": found.words, "sample_available_ns": found.available_ns, "detected_ns": detected_ns})
}

fn compare(
    test: &Trace,
    scalar: Option<&Trace>,
    stimulus: &Stimulus,
    probes: &[Probe],
    mutated: bool,
    engine: &str,
    log: &mut impl Write,
) -> Result<()> {
    if test.batch != stimulus.batch || test.samples.len() != stimulus.words.len() {
        return Err("incompatible trace shape".into());
    }
    let mut first_mutation = vec![None; test.batch];
    let mut first_schedule_mismatch = vec![None; test.batch];
    let mut first_mismatch = vec![None; test.batch];
    let mut planned_edges = vec![None; test.batch];
    if mutated {
        for probe in probes.iter().filter(|probe| probe.lane < test.batch) {
            planned_edges[probe.lane] = Some(probe.edge);
        }
    }
    for (index, &sample) in test.samples.iter().enumerate() {
        let edge = index / test.batch + 1;
        let lane = index % test.batch;
        let word = if edge == 1 { 0 } else { stimulus.words[index] };
        let marked = u64::from(mutated && probes.iter().any(|p| p.trigger == word));
        let expected = scalar.map_or([word, marked], |trace| trace.samples[index].words);
        if sample.words != expected && first_mismatch[lane].is_none() {
            first_mismatch[lane] = Some(mismatch(edge, lane, expected, sample, ns(test.started)));
        }
        if sample.words != [word, 0] && first_mutation[lane].is_none() {
            first_mutation[lane] = Some(mismatch(edge, lane, [word, 0], sample, ns(test.started)));
        }
        let planned = [word, u64::from(planned_edges[lane] == Some(edge))];
        if sample.words[1] != planned[1] && first_schedule_mismatch[lane].is_none() {
            first_schedule_mismatch[lane] = Some(mismatch(edge, lane, planned, sample, ns(test.started)));
        }
    }
    let mut rejected = false;
    let mut earliest_edge = None;
    let mut latest_edge = None;
    let mut min_available = None;
    let mut max_available = None;
    let mut min_detected = None;
    let mut max_detected = None;
    for (lane, (mutation, conformance)) in first_mutation.iter().zip(&first_mismatch).enumerate() {
        let expected = planned_edges[lane];
        let schedule = &first_schedule_mismatch[lane];
        let edge = mutation.as_ref().and_then(|v| v["edge"].as_u64()).map(|e| e as usize);
        let timing = mutation.as_ref().and_then(|v| v["sample_available_ns"].as_u64());
        if let (Some(edge), Some(timing)) = (edge, timing) {
            earliest_edge = Some(earliest_edge.map_or(edge, |old: usize| old.min(edge)));
            latest_edge = Some(latest_edge.map_or(edge, |old: usize| old.max(edge)));
            min_available = Some(min_available.map_or(timing, |old: u64| old.min(timing)));
            max_available = Some(max_available.map_or(timing, |old: u64| old.max(timing)));
        }
        if let Some(timing) = mutation.as_ref().and_then(|v| v["detected_ns"].as_u64()) {
            min_detected = Some(min_detected.map_or(timing, |old: u64| old.min(timing)));
            max_detected = Some(max_detected.map_or(timing, |old: u64| old.max(timing)));
        }
        let ok = conformance.is_none() && schedule.is_none() && edge == expected;
        rejected |= !ok;
        record(log, &json!({
            "kind": "trace_lane", "engine": engine, "batch": test.batch, "lane": lane,
            "mutated": mutated, "conformance_first_diff": conformance, "mutation_first_diff": mutation,
            "mutation_schedule_first_diff": schedule,
            "expected_mutation_edge": expected, "status": if ok { "pass" } else { "incorrect" }
        }))?;
    }
    record(log, &json!({
        "kind": "trace_summary", "engine": engine, "batch": test.batch, "mutated": mutated,
        "earliest_first_failure_edge": earliest_edge, "latest_first_failure_edge": latest_edge,
        "earliest_first_failure_sample_available_ns": min_available,
        "slowest_first_failure_sample_available_ns": max_available,
        "earliest_first_failure_detected_ns": min_detected,
        "slowest_first_failure_detected_ns": max_detected,
        "status": if rejected { "incorrect" } else { "pass" }
    }))?;
    if rejected {
        return Err(format!("trace rejected for {engine}, batch {}, mutated={mutated}", test.batch).into());
    }
    Ok(())
}

fn run(log: &mut impl Write, out: &Path, mode: &str, cycles: usize, seed: u64, large: usize) -> Result<bool> {
    let batches = [1, 16, 256, large];
    let probes = probes(&batches, cycles, seed);
    let condition = probes.iter().map(|p| format!("(q eq {})", p.trigger)).collect::<Vec<_>>().join(" or ");
    let mutant = FIXTURE.replace("marker := 0", &format!("marker := {condition}"));
    record(log, &json!({
        "kind": "manifest", "schema": 1, "mode": mode, "cycles": cycles, "seed": seed,
        "batches": batches, "probes": probes, "generator": "batch_stimulus_word",
        "lane_origin": 0, "edge_origin": 1, "reset_edges": 1, "cpu_threads": 1,
        "scope": "synthetic independent trajectories"
    }))?;

    let mut gpu_missing = false;
    if mode != "cpu" {
        match syl_sim::gpu_cuda::probe_cuda() {
            Ok(()) => record(log, &json!({"kind": "cuda_probe", "status": "pass"}))?,
            Err(reason) => {
                gpu_missing = reason == "nvcc is unavailable" || reason == "nvcc is installed but no usable CUDA device is available";
                record(log, &json!({"kind": "cuda_probe", "status": if gpu_missing { "unavailable" } else { "error" }, "reason": reason}))?;
                if !gpu_missing {
                    return Err("CUDA probe failed".into());
                }
                if mode == "cuda" {
                    return Ok(true);
                }
            }
        }
    }

    for (variant, contents) in [("control", FIXTURE), ("mutant", mutant.as_str())] {
        let mutated = variant == "mutant";
        let (design, design_report) = source(out, variant, contents)?;
        record(log, &design_report)?;
        let ports = Ports::bind(&design)?;
        let begin = Instant::now();
        let fast = FastProgram::new(&design)?;
        record(log, &json!({
            "kind": "compile", "engine": "fast_batch_cpu", "variant": variant, "compile_ns": ns(begin)
        }))?;
        let mut cuda = if mode != "cpu" && !gpu_missing {
            let (runner, metrics) = cuda::Cuda::build(&design, &out.join(variant).join("cuda-sim"))?;
            record(log, &json!({"kind": "compile", "engine": "cuda", "variant": variant, "metrics": metrics}))?;
            Some(runner)
        } else {
            None
        };
        for batch in batches {
            let begin = Instant::now();
            let samples = Stimulus::new(batch, cycles, seed);
            record(log, &json!({
                "kind": "materialize", "batch": batch, "variant": variant, "ns": ns(begin)
            }))?;
            let mut reference = None;
            for engine in ["scalar", "batch_cpu", "fast_batch_cpu"] {
                if mode == "cuda" && engine != "scalar" {
                    continue;
                }
                let begin = Instant::now();
                let mut sim = cpu::Cpu::new(&design, batch, engine, &fast);
                let setup_ns = ns(begin);
                let (detail, detail_metrics) = sim.run(&ports, &samples, true)?;
                compare(&detail, reference.as_ref(), &samples, &probes, mutated, engine, log)?;
                if mode != "cuda" {
                    let begin = Instant::now();
                    let mut sim = cpu::Cpu::new(&design, batch, engine, &fast);
                    let hot_setup_ns = ns(begin);
                    let (hot, hot_metrics) = sim.run(&ports, &samples, false)?;
                    record(log, &json!({
                        "kind": "throughput", "engine": engine, "batch": batch, "cycles": cycles,
                        "mutated": mutated, "hot_setup_ns": hot_setup_ns, "detail_setup_ns": setup_ns,
                        "stimulus_location": "precomputed_host_values", "output_observation": "final_host_words",
                        "comparison_scope": "host_cpu",
                        "hot": hot_metrics, "detail": detail_metrics, "digest": hot.digest(),
                        "trajectories_per_second": batch as f64 * 1e9 / hot_metrics.wall_ns.max(1) as f64,
                        "lane_edges_per_second": (batch * cycles) as f64 * 1e9 / hot_metrics.wall_ns.max(1) as f64
                    }))?;
                    if let Some((lane, (expected, actual))) = detail.final_words().zip(hot.final_words())
                        .enumerate().find(|(_, (expected, actual))| expected != actual)
                    {
                        record(log, &json!({
                            "kind": "hot_first_diff", "engine": engine, "batch": batch, "mutated": mutated,
                            "lane": lane, "edge": cycles, "expected": expected, "actual": actual
                        }))?;
                        return Err("CPU hot/detail final output mismatch".into());
                    }
                }
                if engine == "scalar" {
                    reference = Some(detail);
                }
            }
            if let Some(runner) = &mut cuda {
                let (_, hot) = runner.run(batch, cycles, seed, "summary")?;
                let (detail, detail_metrics) = runner.run(batch, cycles, seed, "trace")?;
                let detail = detail.ok_or("missing CUDA trace")?;
                compare(&detail, reference.as_ref(), &samples, &probes, mutated, "cuda", log)?;
                let elapsed_ms = hot["elapsed_ms"].as_f64().ok_or("missing CUDA execution time")?;
                let runner_ns = hot["runner_wall_ns"].as_u64().ok_or("missing CUDA runner wall")?;
                record(log, &json!({
                    "kind": "throughput", "engine": "cuda", "batch": batch, "cycles": cycles,
                    "mutated": mutated, "hot": hot, "detail": detail_metrics,
                    "stimulus_location": "generated_per_edge_on_device", "output_observation": "bulk_final_device_digest",
                    "comparison_scope": "device_cuda",
                    "trajectories_per_second_wall": batch as f64 * 1e9 / runner_ns.max(1) as f64,
                    "lane_edges_per_second_kernel": (elapsed_ms > 0.0).then(|| (batch * cycles) as f64 * 1e3 / elapsed_ms)
                }))?;
                if hot["digest"].as_u64() != Some(detail.digest()) {
                    record(log, &json!({
                        "kind": "hot_summary_mismatch", "engine": "cuda", "batch": batch, "mutated": mutated,
                        "observed_digest": hot["digest"], "expected_digest": detail.digest()
                    }))?;
                    return Err("CUDA hot/detail digest mismatch".into());
                }
                let cache_dir = out.join(variant).join(format!("cache-{batch}"));
                let cache = cuda::cache_pair(&design, &cache_dir, batch, cycles, seed, detail.digest())?;
                record(log, &json!({
                    "kind": "cuda_cache", "batch": batch, "mutated": mutated, "pair": cache
                }))?;
                if cache.iter().any(|row| row["status"] != "pass") {
                    return Err("CUDA cached launch did not replay the expected digest and cache state".into());
                }
            }
        }
    }
    Ok(gpu_missing)
}

fn execute() -> Result<bool> {
    let args: Vec<_> = env::args().skip(1).collect();
    if args.first().is_some_and(|arg| arg == "lane-array")
        && args.get(2).is_some_and(|mode| matches!(mode.as_str(), "cpu" | "cuda" | "both"))
    {
        return array::execute(&args[1..]);
    }
    if !(2..=5).contains(&args.len()) || !matches!(args[1].as_str(), "cpu" | "cuda" | "both") {
        return Err("usage: syl-batch-study OUT cpu|cuda|both [CYCLES [SEED [LARGE_BATCH]]]".into());
    }
    let cycles: usize = args.get(2).map_or(Ok(96), |s| s.parse())?;
    let seed = args.get(3).map_or(Ok(DEFAULT_SEED), |s| s.parse())?;
    let large: usize = args.get(4).map_or(Ok(512), |s| s.parse())?;
    if !(5..=4096).contains(&cycles) || !(257..=4096).contains(&large) || large * cycles > 1_048_576 {
        return Err("need 5..=4096 cycles, 257..=4096 large lanes, and at most 1048576 lane-edges".into());
    }
    let out = Path::new(&args[0]);
    fs::create_dir(out)?;
    let out = out.canonicalize()?;
    let mut log = BufWriter::new(fs::File::create(out.join("report.ndjson"))?);
    match run(&mut log, &out, &args[1], cycles, seed, large) {
        Ok(missing) => {
            record(&mut log, &json!({"kind": "result", "status": if missing { "cuda_unavailable" } else { "pass" }}))?;
            Ok(missing)
        }
        Err(e) => {
            record(&mut log, &json!({"kind": "result", "status": "failed", "reason": e.to_string()}))?;
            Err(e)
        }
    }
}

fn main() -> ExitCode {
    match execute() {
        Ok(false) => ExitCode::SUCCESS,
        Ok(true) => ExitCode::from(77),
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}
