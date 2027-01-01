#[allow(dead_code)]
#[path = "../examples/bench_cpu_2d/workload.rs"]
mod workload;

use syl_sim::{HwDirection, JitStepOptions, JitStepper, SimDesign};
use workload::{fixture, ports, stimulus};

#[test]
fn feedback_stall_restart_and_assertions_match_full_settle() {
    for case in [
        "Fault",
        "SimpleDualPortRam",
        "LaneArray-N4",
        "FaultHuntPipeline",
        "SharedRamArbiter",
    ] {
        let (ir, top, params) = fixture(case);
        let d = SimDesign::lower(&ir, top, &params).unwrap();
        let inputs = ports(&d, HwDirection::In);
        let outputs = ports(&d, HwDirection::Out);
        let req = outputs[0].id;
        let mut full = JitStepper::new(&d).unwrap();
        for (bits, pending) in [(false, false), (true, false), (false, true), (true, true)] {
            full.restart();
            let options = JitStepOptions {
                sparse: true,
                bits,
                pending,
                count_pending: pending && bits,
                ..Default::default()
            };
            let mut sparse = JitStepper::with_options(&d, Some(&[req]), options).unwrap();
            for cycle in 1..=96 {
                if cycle == 65 {
                    full.restart();
                    sparse.restart();
                    assert_eq!(sparse.pending_counts(), [0; 6]);
                }
                for &p in &inputs {
                    for word in 0..p.width.div_ceil(64) {
                        let time = match cycle {
                            1 | 65 => 1,
                            16..=48 => 16,
                            51 => 500,
                            _ => cycle,
                        };
                        let value = stimulus(p, word, 3073, time);
                        for s in [&mut full, &mut sparse] {
                            s.drive_word(p.id, word as usize, value).unwrap();
                        }
                    }
                }
                full.settle();
                sparse.settle_requests();
                assert_eq!(full.read(req).unwrap(), sparse.read(req).unwrap());
                assert!(sparse.commit().is_err());
                // Consecutive request-only calls must not consume dirty
                // groups outside the request closure.
                sparse.settle_requests();
                assert_eq!(full.read(req).unwrap(), sparse.read(req).unwrap());
                let [groups, q, reads, request_runs, full_runs, repeated] = sparse.pending_counts();
                if options.count_pending {
                    assert!(groups >= q && groups >= reads);
                    assert!(request_runs >= q && repeated <= full_runs);
                } else {
                    assert_eq!(sparse.pending_counts(), [0; 6]);
                }
                let response = inputs.iter().find(|p| !p.reset && !p.inject).unwrap().id;
                for value in [0, !0, 0] {
                    for s in [&mut full, &mut sparse] {
                        s.drive(response, value).unwrap();
                        assert!(s.read(req).is_err());
                        s.settle();
                    }
                    for p in &outputs {
                        for word in 0..p.width.div_ceil(64) as usize {
                            assert_eq!(
                                full.read_word(p.id, word).unwrap(),
                                sparse.read_word(p.id, word).unwrap(),
                                "{case} cycle={cycle} bits={bits} pending={pending} word={word}"
                            );
                        }
                    }
                }
                full.commit().unwrap();
                sparse.commit().unwrap();
                assert_eq!(full.failure(), sparse.failure());
                assert_eq!(full.cycle(), sparse.cycle());
                if case == "Fault" && cycle == 51 {
                    assert_eq!(sparse.failure().unwrap().0, cycle);
                }
            }
        }
    }
}

/// Local diagnostic only. Linux timing uses the board runner and full event checks.
#[test]
#[ignore = "release throughput diagnostic"]
fn sparse_two_phase_benchmark() {
    use std::time::Instant;
    for case in ["LaneArray-N16", "SharedRamArbiter"] {
        let (ir, top, params) = fixture(case);
        let d = SimDesign::lower(&ir, top, &params).unwrap();
        let outputs = ports(&d, HwDirection::Out);
        let inputs = ports(&d, HwDirection::In);
        let req = outputs[0].id;
        let response = inputs.iter().find(|p| !p.reset).unwrap().id;
        let mut expected = None;
        for (sparse, bits, pending) in [
            (false, false, false),
            (true, false, false),
            (true, true, false),
            (true, false, true),
            (true, true, true),
        ] {
            let start = Instant::now();
            let opts = JitStepOptions {
                sparse,
                bits,
                pending,
                ..Default::default()
            };
            let request_ports = [req];
            let requests = pending.then_some(request_ports.as_slice());
            let mut sim = JitStepper::with_options(&d, requests, opts).unwrap();
            let compile_ns = start.elapsed().as_nanos();
            let start = Instant::now();
            let mut checksum = 0u64;
            for cycle in 1..=100_000 {
                for &p in &inputs {
                    for word in 0..p.width.div_ceil(64) {
                        let epoch = if p.reset { cycle } else { cycle / 16 };
                        sim.drive_word(p.id, word as usize, stimulus(p, word, 0, epoch))
                            .unwrap();
                    }
                }
                sim.settle_requests();
                let request = sim.read(req).unwrap();
                sim.drive(response, request).unwrap();
                sim.settle();
                for p in &outputs {
                    for word in 0..p.width.div_ceil(64) as usize {
                        checksum = checksum.rotate_left(7) ^ sim.read_word(p.id, word).unwrap();
                    }
                }
                sim.commit().unwrap();
            }
            let hot_ns = start.elapsed().as_nanos();
            let result = (checksum, sim.failure());
            assert_eq!(*expected.get_or_insert(result), result);
            eprintln!(
                "{case} sparse={sparse} bits={bits} pending={pending} bytes={} compile_ns={compile_ns} hot_ns={hot_ns} checksum={checksum}",
                sim.code_bytes()
            );
        }
    }
}
