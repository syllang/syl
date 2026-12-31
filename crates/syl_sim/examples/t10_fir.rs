//! T10 multirate FIR study, independent of both Linux and the ring example.
#[path = "fixtures/compile_test.rs"]
mod source;
use serde_json::json;
use std::sync::{
    Barrier,
    atomic::{AtomicU16, Ordering},
};
use std::time::Instant;
use std::{env, fs, thread};
use syl_sim::{JitStepper, SignalId, SimDesign};

fn load(file: &str) -> syl_elab::ElaborationOutput {
    let tree = fs::read_to_string(file).unwrap();
    source::compile(&[
        ("std.fixed", include_str!("../../../examples/std/fixed.syl")),
        ("dsp.fir3", include_str!("../../../examples/dsp/fir3.syl")),
        ("study", &tree),
    ])
}

#[derive(Default)]
#[repr(align(64))]
struct Link([AtomicU16; 2]);

#[derive(Clone, Copy)]
enum Sink {
    Probe,
    Transport(usize),
    Band(usize),
}

struct Block {
    id: usize,
    sim: JitStepper,
    rst: SignalId,
    boost: SignalId,
    inputs: Vec<(usize, SignalId)>,
    outputs: Vec<(Sink, SignalId)>,
    raw: Vec<u8>,
    digest: u64,
    comb: usize,
    regs: usize,
}

impl Block {
    fn compile(id: usize, files: &[String], limit: usize, debug: bool, cycles: usize) -> Self {
        let first = 1 + id * (limit - 1) / files.len();
        let end = 1 + (id + 1) * (limit - 1) / files.len();
        let span = first..end;
        let ir = load(&files[id]);
        let design = SimDesign::lower(&ir, "FirTree", &Default::default()).unwrap();
        let sim = JitStepper::new(&design).unwrap();
        assert_eq!(sim.backend(), "cpu-jit");
        let mut inputs = vec![];
        let mut outputs = vec![];

        for i in span.clone() {
            if !span.contains(&(i / 2)) {
                inputs.push((i, sim.port(&format!("rx{i}")).unwrap()));
            }
            if debug {
                for suffix in ["x", "p", "l", "h"] {
                    outputs.push((Sink::Probe, sim.port(&format!("obs{i}{suffix}")).unwrap()));
                }
            }
            for child in [2 * i, 2 * i + 1] {
                if !span.contains(&child) {
                    let sink = if child >= limit {
                        Sink::Band(child - limit)
                    } else {
                        Sink::Transport(child)
                    };
                    outputs.push((sink, sim.port(&format!("tx{child}")).unwrap()));
                }
            }
        }
        let observed = outputs
            .iter()
            .filter(|(sink, _)| !matches!(sink, Sink::Transport(_)))
            .count();
        let raw = Vec::with_capacity(cycles * 2 * observed);
        Self {
            id,
            rst: sim.port("rst").unwrap(),
            boost: sim.port("boost").unwrap(),
            sim,
            inputs,
            outputs,
            raw,
            digest: 0,
            comb: design.comb.len(),
            regs: design.regs.len(),
        }
    }

    fn edge(&mut self, t: usize, word: u16, links: &[Link], capture: bool) {
        let slot = t & 1;
        self.sim
            .drive(self.rst, u64::from((word >> 13) & 1))
            .unwrap();
        self.sim
            .drive(self.boost, u64::from((word >> 14) & 1))
            .unwrap();
        for &(i, port) in &self.inputs {
            let input = if i == 1 {
                word & 8191
            } else {
                links[i].0[slot].load(Ordering::Acquire)
            };
            self.sim.drive(port, u64::from(input)).unwrap();
        }
        self.sim.settle();
        // Observe nodes in heap order. Only bottom-level nodes have leaf ports.
        for &(sink, port) in &self.outputs {
            let value = self.sim.read(port).unwrap() as u16;
            match sink {
                Sink::Transport(j) => {
                    // The same register is in the RTL for an uncut edge.
                    links[j].0[slot ^ 1].store(value, Ordering::Release);
                    continue;
                }
                Sink::Band(band) => {
                    let key = (t * links.len() + band) as u64;
                    self.digest = self
                        .digest
                        .wrapping_add(u64::from(value).wrapping_mul(2 * key + 1));
                }
                Sink::Probe => {}
            }
            if capture {
                self.raw.extend_from_slice(&value.to_le_bytes());
            }
        }
        self.sim.commit().unwrap();
        assert!(
            self.sim.failure().is_none(),
            "assertion in block {} at edge {}",
            self.id,
            t + 1
        );
    }
}

struct Record {
    start: Instant,
    end: Instant,
    stamps: Vec<(Instant, Instant)>,
    blocks: Vec<serde_json::Value>,
    digest: u64,
}

fn main() {
    // Never leave other participants blocked if a worker fails.
    let report = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        report(info);
        std::process::abort();
    }));
    let args = env::args().collect::<Vec<_>>();
    if args[1] == "emit" {
        let ir = load(&args[2]);
        let sv = syl_emit::SystemVerilogBackend::new()
            .emit(ir.hwir().unwrap())
            .unwrap();
        fs::write(&args[3], sv).unwrap();
        return;
    }
    let mode = args[1].as_str();
    assert!(matches!(mode, "detail" | "raw" | "profile" | "hot"));
    let capture = matches!(mode, "detail" | "raw");
    let serial = match args[2].as_str() {
        "serial" => true,
        "parallel" => false,
        _ => panic!("schedule"),
    };
    let depth: usize = args[3].parse().unwrap();
    let limit = 1usize << depth;
    let bytes = fs::read(&args[4]).unwrap();
    assert!(bytes.len() % 2 == 0 && (1..=65572).contains(&(bytes.len() / 2)));
    let words = bytes
        .chunks_exact(2)
        .map(|b| u16::from_le_bytes([b[0], b[1]]))
        .collect::<Vec<_>>();
    let files = &args[5..];
    let n = files.len();
    assert!(matches!(depth, 2 | 5) && matches!(n, 1 | 2 | 4 | 8) && n < limit);
    let workers = if serial { 1 } else { n };
    let gate = Barrier::new(workers);
    let links = (0..limit).map(|_| Link::default()).collect::<Vec<_>>();
    let run = |worker: usize| {
        let mut blocks = (worker..n)
            .step_by(workers)
            .map(|id| {
                Block::compile(
                    id,
                    files,
                    limit,
                    mode == "detail",
                    if capture { words.len() } else { 0 },
                )
            })
            .collect::<Vec<_>>();
        let profile = mode == "profile" && workers > 1;
        let mut stamps = Vec::with_capacity(if profile { words.len() } else { 0 });
        gate.wait();
        let start = Instant::now();
        for (t, &word) in words.iter().enumerate() {
            for block in &mut blocks {
                block.edge(t, word, &links, capture);
            }
            if workers > 1 {
                let arrival = profile.then(Instant::now);
                gate.wait();
                if let Some(a) = arrival {
                    stamps.push((a, Instant::now()));
                }
            }
        }
        let end = Instant::now();
        gate.wait();
        let mut digest = 0u64;
        let mut stats = vec![];
        for b in blocks {
            assert_eq!(b.sim.cycle(), words.len() as u64);
            digest = digest.wrapping_add(b.digest);
            if capture {
                fs::write(format!("part{}.bin", b.id), &b.raw).unwrap();
            }
            stats.push(
                json!({"block":b.id,"commits":b.sim.cycle(),"code_bytes":b.sim.code_bytes(),
                "registers":b.regs,"comb_assignments":b.comb,"trace_bytes":b.raw.len()}),
            );
        }
        Record {
            start,
            end,
            stamps,
            blocks: stats,
            digest,
        }
    };
    let records = thread::scope(|scope| {
        let handles = (1..workers)
            .map(|id| scope.spawn(move || run(id)))
            .collect::<Vec<_>>();
        let mut records = vec![run(0)];
        records.extend(handles.into_iter().map(|handle| handle.join().unwrap()));
        records
    });
    let start = records.iter().map(|r| r.start).min().unwrap();
    let end = records.iter().map(|r| r.end).max().unwrap();
    let mut stats = vec![];
    for (id, r) in records.iter().enumerate() {
        let mut raw = vec![];
        let mut idle = 0u128;
        let mut release = 0u128;
        for (k, &(a, b)) in r.stamps.iter().enumerate() {
            let last = records.iter().map(|v| v.stamps[k].0).max().unwrap();
            idle += (last - a).as_nanos();
            release += (b - last).as_nanos();
            for t in [a, b] {
                raw.extend_from_slice(
                    &u64::try_from((t - start).as_nanos()).unwrap().to_le_bytes(),
                );
            }
        }
        if mode == "profile" {
            fs::write(format!("barrier{id}.bin"), raw).unwrap();
        }
        stats.push(json!({"worker":id,"blocks":r.blocks,"barrier_samples":r.stamps.len(),
            "idle_ns":(mode=="profile").then_some(idle),"release_ns":(mode=="profile").then_some(release)}));
    }
    println!(
        "{}",
        json!({"backend":"cpu-jit","threads":workers,"partitions":n,"mode":mode,
        "cycles":words.len(),"hot_ns":(end-start).as_nanos(),"workers":stats,
        "digest":records.iter().fold(0u64,|s,r|s.wrapping_add(r.digest))})
    );
}
