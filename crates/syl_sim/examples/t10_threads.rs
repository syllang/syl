//! Opt-in ring experiment. See cpu-lab/native-sim/threads/README.md.
#[path = "fixtures/compile_test.rs"]
mod source;

use serde_json::json;
use std::sync::{
    Barrier,
    atomic::{AtomicU64, Ordering},
};
use std::time::Instant;
use std::{env, fs, thread};
use syl_sim::{JitStepper, SimDesign};

#[repr(align(64))]
#[derive(Default)]
struct Link([AtomicU64; 2]);

struct Worker {
    start: Instant,
    end: Instant,
    stamps: Vec<(Instant, Instant)>,
    detail: Vec<u8>,
    digest: u64,
    code: usize,
    comb: usize,
}

fn main() {
    // A panic in a participant would strand its peers inside wait().
    let report = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        report(info);
        std::process::abort();
    }));
    let args: Vec<_> = env::args().collect();
    let load = |path: &str| {
        let src = fs::read_to_string(path).unwrap();
        source::compile(&[("ring", &src)])
    };
    if args[1] == "emit" {
        let ir = load(&args[2]);
        let rtl = syl_emit::SystemVerilogBackend::new()
            .emit(ir.hwir().unwrap())
            .unwrap();
        fs::write(&args[3], rtl).unwrap();
        return;
    }

    let cold = Instant::now();
    let detail = args[1] == "detail";
    let profile = args[1] == "profile";
    assert!(detail || profile || args[1] == "hot");
    let cycles: usize = args[2].parse().unwrap();
    let tiles: usize = args[3].parse().unwrap();
    let files = &args[4..];
    let n = files.len();
    assert!(matches!(n, 1 | 2 | 4 | 8) && tiles >= n && cycles > 4);
    let links: Vec<_> = (0..n).map(|_| Link::default()).collect();
    let gate = Barrier::new(n);
    let run = |id: usize| {
        let first = id * tiles / n;
        let width = (id + 1) * tiles / n - first;
        let ir = load(&files[id]);
        let design = SimDesign::lower(&ir, "Ring", &Default::default()).unwrap();
        assert_eq!(design.regs.len(), width);
        let mut sim = JitStepper::new(&design).unwrap();
        assert_eq!(sim.backend(), "cpu-jit");
        let rst = sim.port("rst").unwrap();
        let word = sim.port("word").unwrap();
        let rx = (n > 1).then(|| sim.port("rx").unwrap());
        let ports: Vec<_> = (first..first + width)
            .map(|i| sim.port(&format!("tx{i}")).unwrap())
            .collect();
        let mut raw = Vec::with_capacity(if detail { 8 * width * cycles } else { 0 });
        let mut stamps = Vec::with_capacity(if profile && n > 1 { cycles } else { 0 });
        let mut digest = 0u64;
        gate.wait();
        let start = Instant::now();
        for cycle in 0..cycles {
            sim.drive(rst, u64::from(cycle < 4)).unwrap();
            sim.drive(word, cycle as u64).unwrap();
            if let Some(port) = rx {
                let prev = &links[(id + n - 1) % n];
                sim.drive(port, prev.0[cycle & 1].load(Ordering::Acquire))
                    .unwrap();
            }
            sim.settle();
            let mut tx = 0;
            for (j, &port) in ports.iter().enumerate() {
                tx = sim.read(port).unwrap();
                let key = (cycle * tiles + first + j) as u64;
                digest = digest.wrapping_add(tx.wrapping_mul(2 * key + 1));
                if detail {
                    raw.extend_from_slice(&tx.to_le_bytes());
                }
            }
            sim.commit().unwrap();
            if n > 1 {
                // Each link carries the post-edge register for the NEXT cycle.
                // The other slot stays immutable until all readers reach the gate.
                links[id].0[(cycle + 1) & 1]
                    .store(if cycle < 4 { 0 } else { tx }, Ordering::Release);
                let arrival = profile.then(Instant::now);
                gate.wait();
                if let Some(a) = arrival {
                    stamps.push((a, Instant::now()));
                }
            }
        }
        let end = Instant::now();
        assert_eq!(sim.cycle(), cycles as u64);
        assert!(sim.failure().is_none());
        Worker {
            start,
            end,
            stamps,
            detail: raw,
            digest,
            code: sim.code_bytes(),
            comb: design.comb.len(),
        }
    };
    // The caller owns partition 0. No extra coordinator thread in the hot loop.
    let workers = thread::scope(|s| {
        let handles: Vec<_> = (1..n).map(|id| s.spawn(move || run(id))).collect();
        let mut all = vec![run(0)];
        all.extend(handles.into_iter().map(|h| h.join().unwrap()));
        all
    });
    let begin = workers.iter().map(|w| w.start).min().unwrap();
    let end = workers.iter().map(|w| w.end).max().unwrap();
    let mut stats = vec![];
    for (id, w) in workers.iter().enumerate() {
        if detail {
            fs::write(format!("part{id}.bin"), &w.detail).unwrap();
        }
        let mut idle = 0;
        let mut barrier = 0;
        let mut samples = Vec::new();
        for (k, &(arrive, leave)) in w.stamps.iter().enumerate() {
            samples.extend_from_slice(
                &u64::try_from((arrive - begin).as_nanos())
                    .unwrap()
                    .to_le_bytes(),
            );
            samples.extend_from_slice(
                &u64::try_from((leave - begin).as_nanos())
                    .unwrap()
                    .to_le_bytes(),
            );
            let last = workers.iter().map(|v| v.stamps[k].0).max().unwrap();
            idle += (last - arrive).as_nanos();
            barrier += (leave - last).as_nanos();
        }
        if profile {
            fs::write(format!("barrier{id}.bin"), samples).unwrap();
        }
        stats.push(json!({
            "worker": id, "commits": cycles, "code_bytes": w.code, "comb_assignments": w.comb,
            "idle_ns": profile.then_some(idle), "release_ns": profile.then_some(barrier),
            "barrier_call_ns": profile.then_some(idle + barrier),
            "barrier_calls": if n > 1 {cycles} else {0},
        }));
    }
    println!(
        "{}",
        json!({
            "backend": "cpu-jit", "threads": n, "cycles": cycles, "workers": stats,
            "digest": workers.iter().fold(0u64, |v, w| v.wrapping_add(w.digest)),
            "hot_ns": (end - begin).as_nanos(), "setup_ns": (begin - cold).as_nanos(),
        })
    );
}
