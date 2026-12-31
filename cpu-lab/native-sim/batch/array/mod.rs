//! Explicit research path for the production LaneArray example.
#[cfg(test)]
#[path = "array_test.rs"]
mod array_test;
mod oracle;

use std::{
    fs,
    io::{BufWriter, Write},
    path::Path,
    process::Command,
    time::Instant,
};

use serde_json::{Value as Json, json};
use sha2::{Digest, Sha256};
use syl_session::{
    AnalysisHost, ProjectConfig,
    instance::{Instance, InstanceMode, parse_parameters},
};
use syl_sim::{
    BatchCpuSimulator, FastBatchCpuSimulator, FastProgram, HwDirection, SignalId, SimDesign,
    Simulator, StateMode, Value, batch_stimulus_word,
};
use syl_span::DiagnosticSeverity;

use super::{DEFAULT_SEED, Result, cuda, ns, record};

const STREAM: &str = include_str!("../../../../examples/std/stream.syl");
const ARRAY: &str = include_str!("../../../../examples/mvp/lane_array.syl");
#[cfg(test)]
const WRAPPER: &str = include_str!("top.syl");
const CHANNELS: usize = 16;
const PACKED: usize = 11;
const INPUT_NAMES: [&str; 6] = [
    "rst",
    "lane_ids",
    "in_streams_payload",
    "in_streams_valid",
    "out_streams_ready",
    "marker_key",
];
const INPUT_WIDTHS: [u32; 6] = [1, 128, 656, 16, 16, 48];
const OUTPUT_NAMES: [&str; 4] = [
    "out_streams_payload",
    "out_streams_valid",
    "in_streams_ready",
    "marker",
];
const OUTPUT_WIDTHS: [u32; 4] = [656, 16, 16, 1];
const OUTPUT_WORDS: usize = PACKED + 3;

#[derive(Clone, Copy)]
struct Port {
    signal: SignalId,
    width: u32,
    base: u64,
}

impl Port {
    fn words(self) -> usize {
        self.width.div_ceil(64) as usize
    }

    fn limb_width(self, word: usize) -> u32 {
        (self.width - word as u32 * 64).min(64)
    }

    fn stimulus(self, seed: u64, lane: usize, edge: usize, word: usize) -> u64 {
        batch_stimulus_word(seed, lane, edge as u64, self.base, word as u32)
            & (u64::MAX >> (64 - self.limb_width(word)))
    }

    fn value(self, words: &[u64]) -> Result<Value> {
        let values: Vec<_> = words
            .iter()
            .enumerate()
            .rev()
            .map(|(i, &word)| Value::from_u64(self.limb_width(i), word))
            .collect();
        Value::concat(&values).ok_or_else(|| "cannot assemble input port".into())
    }
}

struct Ports {
    inputs: [Port; 6],
    outputs: [(usize, Port); 4],
}

impl Ports {
    fn bind(design: &SimDesign) -> Result<Self> {
        let mut input = [None; 6];
        let mut output = [None; 4];
        let mut base = 0;
        let mut out_word = 0;
        let mut clk = None;
        for p in design.top_ports() {
            let width = design.signal(p.signal).width;
            let port = Port {
                signal: p.signal,
                width,
                base,
            };
            base += u64::from(width.div_ceil(64));
            match p.direction {
                HwDirection::In if p.name == "clk" && width == 1 => clk = Some(p.signal),
                HwDirection::In => {
                    let i = INPUT_NAMES
                        .iter()
                        .position(|&n| n == p.name)
                        .ok_or_else(|| format!("unknown input {}", p.name))?;
                    if input[i].is_some() || INPUT_WIDTHS[i] != width {
                        return Err(format!("invalid input {}", p.name).into());
                    }
                    input[i] = Some(port);
                }
                HwDirection::Out => {
                    let i = OUTPUT_NAMES
                        .iter()
                        .position(|&n| n == p.name)
                        .ok_or_else(|| format!("unknown output {}", p.name))?;
                    if output[i].is_some() || OUTPUT_WIDTHS[i] != width {
                        return Err(format!("invalid output {}", p.name).into());
                    }
                    output[i] = Some((out_word, port));
                    out_word += port.words();
                }
                _ => return Err(format!("unsupported direction on {}", p.name).into()),
            }
        }
        let [
            Some(reset),
            Some(tags),
            Some(payload),
            Some(valid),
            Some(ready),
            Some(key),
        ] = input
        else {
            return Err("missing LaneArray physical input".into());
        };
        let [Some(data), Some(valid_out), Some(ready_in), Some(marker)] = output else {
            return Err("missing LaneArray physical output".into());
        };
        if design.clocks.len() != 1
            || Some(design.clocks[0].signal) != clk
            || design.resets.len() != 1
            || design.resets[0].signal != reset.signal
            || design.resets[0].polarity != syl_sim::HwResetPolarity::ActiveHigh
            || out_word != OUTPUT_WORDS
        {
            return Err("unexpected LaneArray clock, reset or output layout".into());
        }
        Ok(Self {
            inputs: [reset, tags, payload, valid, ready, key],
            outputs: [data, valid_out, ready_in, marker],
        })
    }

    fn input(&self, seed: u64, lane: usize, edge: usize) -> oracle::Input {
        let [_, tags, payload, valid, ready, key] = self.inputs;
        oracle::Input {
            reset: edge == 1,
            tags: std::array::from_fn(|w| tags.stimulus(seed, lane, edge, w)),
            payload: std::array::from_fn(|w| payload.stimulus(seed, lane, edge, w)),
            valid: valid.stimulus(seed, lane, edge, 0),
            ready: ready.stimulus(seed, lane, edge, 0),
            key: key.stimulus(seed, lane, edge, 0),
        }
    }

    fn canonical(
        &self,
        actual: impl Fn(usize, Port, usize) -> Result<u64>,
    ) -> Result<[u64; OUTPUT_WORDS]> {
        let mut words = [0; OUTPUT_WORDS];
        let mut dest = 0;
        for (base, port) in self.outputs {
            for i in 0..port.words() {
                words[dest] = actual(base, port, i)?;
                if words[dest] > u64::MAX >> (64 - port.limb_width(i)) {
                    return Err("output limb exceeds port width".into());
                }
                dest += 1;
            }
        }
        Ok(words)
    }

    fn digest(&self, frames: &[[u64; OUTPUT_WORDS]]) -> u64 {
        let mut digest = 0u64;
        for (lane, words) in frames.iter().enumerate() {
            let mut offset = 0;
            for (base, port) in self.outputs {
                for i in 0..port.words() {
                    let weight = 2 * ((base + i) * frames.len() + lane) + 1;
                    digest = digest.wrapping_add(words[offset].wrapping_mul(weight as u64));
                    offset += 1;
                }
            }
        }
        digest
    }
}

fn with_marker(condition: &str) -> Result<String> {
    const PORT: &str = "    out_streams: out [N] Stream<LaneWord<W>>.source,";
    let (body, end) = ARRAY
        .rsplit_once('}')
        .ok_or("missing LaneArray closing brace")?;
    if !end.trim().is_empty() || body.matches(PORT).count() != 1 {
        return Err("LaneArray declarations changed; inspect marker instrumentation".into());
    }
    let ports = format!("{PORT}\n    marker_key: in UInt<48>,\n    marker: out Bit,");
    let body = body.replacen(PORT, &ports, 1);
    Ok(format!(
        "{body}\n    reg flag: Bit reset(rst, 0)\n    next flag := {condition}\n    marker := flag\n}}\n"
    ))
}

fn source(out: &Path, condition: &str) -> Result<(SimDesign, Json)> {
    load_source(
        out,
        &with_marker(condition)?,
        "LaneArray",
        &["W=32", "N=16"],
    )
}

fn load_source(
    out: &Path,
    contents: &str,
    top: &str,
    params: &[&str],
) -> Result<(SimDesign, Json)> {
    let std = out.join("std");
    fs::create_dir_all(&std)?;
    let library = std.join("stream.syl");
    fs::write(&library, STREAM)?;
    let file = out.join("lane_array.syl");
    fs::write(&file, contents)?;
    let timer = Instant::now();
    let config = ProjectConfig::new()
        .with_workspace_root(out.into())
        .with_search_roots(vec![], vec![out.into()]);
    let mut host = AnalysisHost::with_config(config);
    let snapshot = host.load(&[file, library])?;
    for d in snapshot
        .diagnostics()
        .iter()
        .chain(&snapshot.semantic_diagnostics())
    {
        if d.severity == DiagnosticSeverity::Error {
            return Err(d.to_string().into());
        }
    }
    let instance = Instance::resolve(
        &snapshot,
        None,
        top,
        &parse_parameters(&params.iter().map(|p| (*p).to_string()).collect::<Vec<_>>())?,
        InstanceMode::Concrete,
    )?;
    let design = SimDesign::from_hwir(
        snapshot.hwir().ok_or("missing HWIR")?,
        instance.module(),
        instance.parameters(),
    )?;
    Ok((
        design,
        json!({
            "kind": "source", "load_lower_ns": ns(timer), "top": top, "parameters": params,
            "source_sha256": format!("{:x}", Sha256::digest(contents)),
            "stream_sha256": format!("{:x}", Sha256::digest(STREAM))
        }),
    ))
}

#[derive(Clone, Copy)]
struct Sample {
    words: [u64; OUTPUT_WORDS],
    available_ns: u64,
}

struct Capture {
    started: Instant,
    samples: Vec<Sample>,
}

fn from_value(value: &Value, port: Port, word: usize) -> Result<u64> {
    value
        .slice((word * 64) as u32, port.limb_width(word))
        .as_u64()
        .ok_or_else(|| "output has unknown bits".into())
}

struct Work<'a> {
    ports: &'a Ports,
    batch: usize,
    cycles: usize,
    seed: u64,
}

impl Work<'_> {
    fn stimulus(&self, lane: usize, edge: usize) -> oracle::Input {
        self.ports.input(self.seed, lane, edge)
    }

    fn cpu(
        &self,
        design: &SimDesign,
        program: &FastProgram,
        engine: &str,
        detail: bool,
    ) -> Result<(Capture, super::Metrics, u64, u64)> {
        let setup = Instant::now();
        let mut lane_ref = Vec::new();
        let mut batch_ref = None;
        let mut fast = None;
        match engine {
            "scalar" => {
                lane_ref = (0..self.batch)
                    .map(|_| Simulator::with_mode(design, StateMode::TwoState))
                    .collect()
            }
            "batch_cpu" => batch_ref = Some(BatchCpuSimulator::new(design, self.batch)),
            "fast_batch_cpu" => fast = Some(FastBatchCpuSimulator::new(program, self.batch, 64)),
            _ => return Err(format!("unknown CPU engine {engine}").into()),
        }
        // Input materialization has one common representation. FastBatch reads
        // words; both value engines convert at the host input boundary.
        let setup_ns = ns(setup);
        let input_timer = Instant::now();
        let input: Vec<_> = (1..=self.cycles)
            .flat_map(|edge| (0..self.batch).map(move |lane| self.stimulus(lane, edge)))
            .collect();
        let input_generate_ns = ns(input_timer);
        let started = Instant::now();
        let empty = Sample {
            words: [0; OUTPUT_WORDS],
            available_ns: 0,
        };
        let mut samples = vec![empty; self.batch * if detail { self.cycles } else { 1 }];
        let mut metrics = super::Metrics::default();
        let mut capture = |lane: usize, edge: usize, words: [u64; OUTPUT_WORDS]| {
            let offset = if detail { (edge - 1) * self.batch } else { 0 };
            samples[offset + lane] = Sample {
                words,
                available_ns: if detail { ns(started) } else { 0 },
            };
        };
        if let Some(sim) = &mut fast {
            let result =
                std::sync::Mutex::new(Ok::<_, Box<dyn std::error::Error + Send + Sync>>(()));
            let state = std::sync::Mutex::new((&mut metrics, &mut capture));
            sim.for_each_tile(1, |first, tile| {
                let mut result = result.lock().unwrap();
                if result.is_err() {
                    return;
                }
                let mut state = state.lock().unwrap();
                let (metric, save) = &mut *state;
                for edge in 1..=self.cycles {
                    let row = &input[(edge - 1) * self.batch + first..][..tile.lanes()];
                    let timer = Instant::now();
                    for (port_index, port) in self.ports.inputs.into_iter().enumerate() {
                        for word in 0..port.words() {
                            for (stimulus, dest) in
                                row.iter().zip(tile.input_word(program, port.signal, word))
                            {
                                *dest = stimulus.values()[port_index][word];
                            }
                        }
                    }
                    metric.input_ns += ns(timer);
                    let timer = Instant::now();
                    if let Err((lane, edge)) = tile.tick(program) {
                        *result = Err(format!(
                            "unexpected FastBatch failure {}:{edge}",
                            first + lane
                        )
                        .into());
                        return;
                    }
                    metric.step_ns += ns(timer);
                    if detail || edge == self.cycles {
                        let timer = Instant::now();
                        for lane in 0..tile.lanes() {
                            match self
                                .ports
                                .canonical(|_, p, w| Ok(tile.word(program, p.signal, w)[lane]))
                            {
                                Ok(words) => save(first + lane, edge, words),
                                Err(error) => {
                                    *result = Err(error.to_string().into());
                                    return;
                                }
                            }
                        }
                        metric.output_ns += ns(timer);
                    }
                }
            });
            result.into_inner().unwrap().map_err(|e| e.to_string())?;
        } else {
            for edge in 1..=self.cycles {
                let row = &input[(edge - 1) * self.batch..][..self.batch];
                let timer = Instant::now();
                for (lane, input) in row.iter().enumerate() {
                    for (port, words) in self.ports.inputs.into_iter().zip(input.values()) {
                        let value = port.value(words)?;
                        if let Some(sim) = &mut batch_ref {
                            sim.drive(lane, port.signal, value)?;
                        } else {
                            lane_ref[lane].drive(port.signal, value)?;
                        }
                    }
                }
                metrics.input_ns += ns(timer);
                let timer = Instant::now();
                if let Some(sim) = &mut batch_ref {
                    sim.tick("clk")?;
                } else {
                    for sim in &mut lane_ref {
                        sim.tick("clk")?;
                    }
                }
                metrics.step_ns += ns(timer);
                if detail || edge == self.cycles {
                    let timer = Instant::now();
                    for lane in 0..self.batch {
                        let words = self.ports.canonical(|_, p, w| {
                            let v = if let Some(sim) = &batch_ref {
                                sim.read(lane, p.signal).ok_or("missing batch lane")?
                            } else {
                                lane_ref[lane].read(p.signal)
                            };
                            from_value(v, p, w)
                        })?;
                        capture(lane, edge, words);
                    }
                    metrics.output_ns += ns(timer);
                }
            }
        }
        metrics.wall_ns = ns(started);
        Ok((
            Capture { started, samples },
            metrics,
            setup_ns,
            input_generate_ns,
        ))
    }

    fn cuda(&self, runner: &cuda::Cuda, mode: &str) -> Result<(Option<Capture>, Json)> {
        let started = Instant::now();
        let output = Command::new(runner.executable())
            .args([
                self.batch.to_string(),
                self.cycles.to_string(),
                "128".into(),
                mode.into(),
                self.seed.to_string(),
            ])
            .output()?;
        let wall = ns(started);
        if !output.status.success() {
            return Err(format!(
                "CUDA {}: {}",
                output.status,
                String::from_utf8_lossy(&output.stderr)
            )
            .into());
        }
        let mut metrics: Json = serde_json::from_slice(&output.stdout)?;
        if metrics["batch"].as_u64() != Some(self.batch as u64)
            || metrics["cycles"].as_u64() != Some(self.cycles as u64)
            || ["fail_assert", "fail_batch", "fail_cycle"]
                .iter()
                .any(|k| metrics.get(*k) != Some(&Json::Null))
        {
            return Err("invalid CUDA result header or unexpected assertion".into());
        }
        let raw = metrics
            .as_object_mut()
            .ok_or("CUDA result must be an object")?
            .remove("samples")
            .ok_or("CUDA result missing samples")?;
        let raw = raw.as_array().ok_or("CUDA samples must be an array")?;
        let count = self.batch * self.cycles;
        let mut capture = None;
        if mode == "trace" {
            if raw.len() != count * OUTPUT_WORDS {
                return Err(format!("invalid CUDA sample count {}", raw.len()).into());
            }
            let mut samples = Vec::with_capacity(count);
            for edge in 0..self.cycles {
                for lane in 0..self.batch {
                    let words = self.ports.canonical(|base, _, limb| {
                        raw[(edge * OUTPUT_WORDS + base + limb) * self.batch + lane]
                            .as_u64()
                            .ok_or_else(|| "CUDA sample is not a known word".into())
                    })?;
                    samples.push(Sample {
                        words,
                        available_ns: wall,
                    });
                }
            }
            capture = Some(Capture { started, samples });
        } else if !raw.is_empty() {
            return Err("unexpected CUDA hot samples".into());
        }
        let expected_bytes = 16 + raw.len() * 8;
        if metrics["d2h_bytes"].as_u64() != Some(expected_bytes as u64)
            || ["elapsed_ms", "h2d_ms", "d2h_ms", "reduction_ms"]
                .iter()
                .any(|k| {
                    !metrics[k]
                        .as_f64()
                        .is_some_and(|v| v.is_finite() && v >= 0.0)
                })
        {
            return Err("invalid CUDA transfer evidence".into());
        }
        metrics["h2d_bytes"] = json!(16);
        metrics["runner_wall_ns"] = json!(wall);
        Ok((capture, metrics))
    }
}

fn compare(
    work: &Work<'_>,
    capture: &Capture,
    engine: &str,
    mutated: bool,
    plan: &[(usize, usize)],
    log: &mut impl Write,
) -> Result<Vec<[u64; OUTPUT_WORDS]>> {
    if capture.samples.len() != work.batch * work.cycles {
        return Err("incomplete trace".into());
    }
    let mut failed = false;
    let mut maximum_detected_ns = None;
    let mut maximum_available_ns = None;
    let mut earliest_edge = None;
    let mut latest_edge = None;
    let mut final_words = vec![[0; OUTPUT_WORDS]; work.batch];
    for (lane, final_row) in final_words.iter_mut().enumerate() {
        let mut model = oracle::LaneArray::default();
        let mut first_error = None;
        let mut first_marker = None;
        let planned = mutated
            .then(|| plan.iter().find(|p| p.0 == lane).map(|p| p.1))
            .flatten();
        for edge in 1..=work.cycles {
            let expected = model.edge(&work.stimulus(lane, edge), planned == Some(edge));
            let sample = capture.samples[(edge - 1) * work.batch + lane];
            let detected = || ns(capture.started);
            if first_error.is_none()
                && let Some(word) = expected.iter().zip(sample.words).position(|(a, b)| *a != b)
            {
                let mut port_start = 0;
                let port = OUTPUT_WIDTHS
                    .iter()
                    .enumerate()
                    .find_map(|(index, &width)| {
                        let start = port_start;
                        port_start += width.div_ceil(64) as usize;
                        (word < port_start).then_some((OUTPUT_NAMES[index], word - start))
                    })
                    .ok_or("unknown output word")?;
                first_error = Some(json!({
                    "edge": edge, "port": port.0, "limb": port.1,
                    "expected": expected[word], "actual": sample.words[word],
                    "sample_available_ns": sample.available_ns, "detected_ns": detected()
                }));
            }
            if first_marker.is_none() && sample.words[OUTPUT_WORDS - 1] != 0 {
                let detected_ns = detected();
                maximum_detected_ns =
                    Some(maximum_detected_ns.map_or(detected_ns, |old: u64| old.max(detected_ns)));
                maximum_available_ns = Some(
                    maximum_available_ns
                        .map_or(sample.available_ns, |old: u64| old.max(sample.available_ns)),
                );
                earliest_edge = Some(earliest_edge.map_or(edge, |old: usize| old.min(edge)));
                latest_edge = Some(latest_edge.map_or(edge, |old: usize| old.max(edge)));
                first_marker = Some(json!({
                    "edge": edge, "port": "marker", "expected_control": 0,
                    "actual": sample.words[OUTPUT_WORDS - 1],
                    "sample_available_ns": sample.available_ns, "detected_ns": detected_ns
                }));
            }
            *final_row = expected;
        }
        failed |= first_error.is_some();
        record(
            log,
            &json!({
                "kind": "trace_lane", "engine": engine, "mutated": mutated, "batch": work.batch, "lane": lane,
                "expected_marker_edge": planned, "first_marker": first_marker, "first_error": first_error
            }),
        )?;
    }
    record(
        log,
        &json!({
            "kind": "trace_summary", "engine": engine, "mutated": mutated, "batch": work.batch,
            "earliest_marker_edge": earliest_edge, "latest_marker_edge": latest_edge,
            "slowest_first_marker_detected_ns": maximum_detected_ns,
            "slowest_first_marker_sample_available_ns": maximum_available_ns,
            "status": if failed { "incorrect" } else { "pass" }
        }),
    )?;
    if failed {
        return Err(format!(
            "{engine} disagrees with LaneArray oracle at batch {}",
            work.batch
        )
        .into());
    }
    Ok(final_words)
}

fn study(
    out: &Path,
    log: &mut impl Write,
    mode: &str,
    batches: [usize; 4],
    cycles: usize,
    seed: u64,
) -> Result<bool> {
    record(
        log,
        &json!({
            "kind": "manifest", "schema": 1, "model": "LaneArray-N16-W32",
            "mode": mode, "batches": batches, "cycles": cycles, "seed": seed,
            "generator": "T3", "observation": "post-edge-settled-low", "cpu_threads": 1
        }),
    )?;
    let gpu_missing = if mode != "cpu" {
        match syl_sim::gpu_cuda::probe_cuda() {
            Ok(()) => {
                record(log, &json!({"kind": "cuda_probe", "status": "pass"}))?;
                false
            }
            Err(reason) => {
                let missing = matches!(
                    reason.as_str(),
                    "nvcc is unavailable"
                        | "nvcc is installed but no usable CUDA device is available"
                );
                record(
                    log,
                    &json!({
                        "kind": "cuda_probe", "status": if missing { "unavailable" } else { "error" },
                        "reason": reason
                    }),
                )?;
                if !missing {
                    return Err(reason.into());
                }
                true
            }
        }
    } else {
        false
    };
    if mode == "cuda" && gpu_missing {
        return Ok(true);
    }
    let (control, control_report) = source(&out.join("control"), "0")?;
    let baseline = Ports::bind(&control)?;
    let schedule: Vec<_> = batches
        .iter()
        .enumerate()
        .map(|(index, batch)| (batch - 1, 2 + index * (cycles - 2) / 3))
        .collect();
    let keys: Vec<_> = schedule
        .iter()
        .map(|&(lane, edge)| baseline.input(seed, lane, edge).key)
        .collect();
    let condition = keys
        .iter()
        .map(|key| format!("(marker_key eq {key})"))
        .collect::<Vec<_>>()
        .join(" or ");
    record(
        log,
        &json!({
            "kind": "schedule", "events": schedule, "keys": keys,
            "input_bases": baseline.inputs.map(|p| p.base),
            "cuda_output_word_bases": baseline.outputs.map(|(base, _)| base),
            "input_names": INPUT_NAMES, "output_names": OUTPUT_NAMES,
        }),
    )?;
    let (mutant, mutant_report) = source(&out.join("mutant"), &condition)?;
    for (mutated, design, source) in [
        (false, control, control_report),
        (true, mutant, mutant_report),
    ] {
        let variant = if mutated { "mutant" } else { "control" };
        record(
            log,
            &json!({"kind": "variant_source", "mutated": mutated, "source": source}),
        )?;
        let ports = Ports::bind(&design)?;
        if ports.inputs.map(|p| p.base) != baseline.inputs.map(|p| p.base)
            || ports.outputs.map(|(base, _)| base) != baseline.outputs.map(|(base, _)| base)
        {
            return Err("mutation changed T3 port layout".into());
        }
        let timer = Instant::now();
        let fast = FastProgram::new(&design)?;
        record(
            log,
            &json!({"kind": "compile", "engine": "fast_batch_cpu", "mutated": mutated, "compile_ns": ns(timer)}),
        )?;
        let runner = if mode != "cpu" && !gpu_missing {
            let (runner, metrics) =
                cuda::Cuda::build(&design, &out.join(variant).join("cuda-array"))?;
            record(
                log,
                &json!({"kind": "compile", "engine": "cuda", "mutated": mutated, "metrics": metrics}),
            )?;
            Some(runner)
        } else {
            None
        };
        for batch in batches {
            let work = Work {
                ports: &ports,
                batch,
                cycles,
                seed,
            };
            for engine in ["scalar", "batch_cpu", "fast_batch_cpu"] {
                if mode == "cuda" && engine != "scalar" {
                    continue;
                }
                let (trace, detail_metrics, _, detail_materialize) =
                    work.cpu(&design, &fast, engine, true)?;
                let expected = compare(&work, &trace, engine, mutated, &schedule, log)?;
                if mode != "cuda" {
                    let (hot, metrics, setup_ns, materialize_ns) =
                        work.cpu(&design, &fast, engine, false)?;
                    if let Some(lane) = expected
                        .iter()
                        .zip(&hot.samples)
                        .position(|(a, b)| *a != b.words)
                    {
                        record(
                            log,
                            &json!({
                                "kind": "hot_first_diff", "engine": engine, "mutated": mutated,
                                "batch": batch, "lane": lane, "edge": cycles,
                                "expected": expected[lane], "actual": hot.samples[lane].words
                            }),
                        )?;
                        return Err("CPU hot output mismatch".into());
                    }
                    record(
                        log,
                        &json!({
                            "kind": "throughput", "engine": engine, "mutated": mutated, "batch": batch,
                            "scope": "host_cpu", "hot": metrics, "detail": detail_metrics,
                            "digest": ports.digest(&expected), "setup_ns": setup_ns,
                            "materialize_ns": materialize_ns, "detail_materialize_ns": detail_materialize
                        }),
                    )?;
                }
            }
            if let Some(runner) = &runner {
                let (_, hot) = work.cuda(runner, "summary")?;
                let (trace, detail) = work.cuda(runner, "trace")?;
                let trace = trace.ok_or("missing CUDA trace")?;
                let expected = compare(&work, &trace, "cuda", mutated, &schedule, log)?;
                let digest = ports.digest(&expected);
                if hot["digest"].as_u64() != Some(digest)
                    || detail["digest"].as_u64() != Some(digest)
                {
                    record(
                        log,
                        &json!({
                            "kind": "summary_mismatch", "engine": "cuda", "batch": batch, "mutated": mutated,
                            "expected": digest, "hot": hot["digest"], "detail": detail["digest"]
                        }),
                    )?;
                    return Err("CUDA digest mismatch".into());
                }
                record(
                    log,
                    &json!({
                        "kind": "throughput", "engine": "cuda", "mutated": mutated, "batch": batch,
                        "scope": "device_cuda", "hot": hot, "detail": detail, "digest": digest
                    }),
                )?;
                let cache = cuda::cache_pair(
                    &design,
                    &out.join(variant).join(format!("cache-{batch}")),
                    batch,
                    cycles,
                    seed,
                    digest,
                )?;
                record(
                    log,
                    &json!({"kind": "cuda_cache", "batch": batch, "mutated": mutated, "pair": cache}),
                )?;
                if cache.iter().any(|row| row["status"] != "pass") {
                    return Err("CUDA cache pair failed validation".into());
                }
            }
        }
    }
    Ok(gpu_missing)
}

pub(super) fn execute(args: &[String]) -> Result<bool> {
    if !(2..=5).contains(&args.len()) || !matches!(args[1].as_str(), "cpu" | "cuda" | "both") {
        return Err(
            "usage: syl-batch-study lane-array OUT cpu|cuda|both [CYCLES [SEED [LARGE_BATCH]]]"
                .into(),
        );
    }
    let cycles = args.get(2).map_or(Ok(8usize), |s| s.parse())?;
    let seed = args.get(3).map_or(Ok(DEFAULT_SEED), |s| s.parse())?;
    let large = args.get(4).map_or(Ok(257usize), |s| s.parse())?;
    if !(5..=128).contains(&cycles) || !(257..=1024).contains(&large) {
        return Err("need 5..=128 edges and 257..=1024 lanes for LaneArray".into());
    }
    let out = Path::new(&args[0]);
    fs::create_dir(out)?;
    let out = out.canonicalize()?;
    let mut log = BufWriter::new(fs::File::create(out.join("report.ndjson"))?);
    match study(&out, &mut log, &args[1], [1, 16, 256, large], cycles, seed) {
        Ok(missing) => {
            record(
                &mut log,
                &json!({"kind": "result", "status": if missing { "cuda_unavailable" } else { "pass" }}),
            )?;
            Ok(missing)
        }
        Err(error) => {
            record(
                &mut log,
                &json!({"kind": "result", "status": "failed", "reason": error.to_string()}),
            )?;
            Err(error)
        }
    }
}
