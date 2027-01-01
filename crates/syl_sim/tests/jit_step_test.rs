#[allow(dead_code)]
#[path = "../examples/bench_cpu_2d/workload.rs"]
mod workload;

use syl_sim::*;

fn lower(source: &str) -> SimDesign {
    SimDesign::lower(
        &workload::compile(&[("fixture", source)]),
        "Top",
        &Default::default(),
    )
    .unwrap()
}

#[test]
fn response_can_change_request_and_only_the_last_settle_is_sampled() {
    let d = lower(
        r#"
cell Top<D: Domain>(clk: in Clock<D>, rst: in Reset<D>, error: in Bit,
                    valid: out Bit, prev: out Bit) {
    reg q: Bit reset(rst, 0)
    signal ok: Bit
    ok := not error
    next q := ok
    valid := ok
    prev := q
    assert(ok)
}"#,
    );
    let full = JitStepper::new(&d).unwrap();
    let valid = full.port("valid").unwrap();
    let error = full.port("error").unwrap();
    let prev = full.port("prev").unwrap();
    let clk = full.port("clk").unwrap();
    let rst = full.port("rst").unwrap();
    assert!(JitStepper::with_requests(&d, &[error]).is_err());
    let sliced = JitStepper::with_requests(&d, &[valid]).unwrap();
    for (limited, mut sim) in [(false, full), (true, sliced)] {
        assert_eq!(sim.backend(), "cpu-jit");
        assert!(sim.code_bytes() > 0);
        assert!(sim.drive(clk, 1).is_err());
        assert!(sim.drive(valid, 1).is_err());
        assert!(sim.port("unknown").is_err());
        assert!(sim.read(valid).is_err());
        for segment in [2, 0, 4] {
            for _ in 0..segment {
                let cycle = sim.cycle();
                let bad = u64::from(cycle >= 3);
                sim.drive(rst, u64::from(cycle == 0)).unwrap();
                sim.drive(error, 1 - bad).unwrap();
                sim.settle_requests();
                assert_eq!(sim.read(valid).unwrap(), bad);
                if limited {
                    assert!(sim.read(prev).is_err());
                    assert!(sim.commit().is_err());
                }
                sim.drive(error, bad).unwrap();
                assert!(sim.read(valid).is_err());
                assert!(sim.commit().is_err());
                sim.settle();
                sim.settle();
                assert_eq!(sim.read(valid).unwrap(), 1 - bad);
                assert_eq!(sim.read(prev).unwrap(), u64::from(matches!(cycle, 2 | 3)));
                assert_eq!(sim.failure(), (cycle >= 4).then_some((4, AssertId(0))));
                sim.commit().unwrap();
                assert!(sim.commit().is_err());
                assert!(sim.read(prev).is_err());
            }
        }
        assert_eq!(sim.cycle(), 6);
        assert_eq!(sim.failure(), Some((4, AssertId(0))));
        sim.restart();
        sim.settle();
        assert_eq!(sim.read(prev).unwrap(), 0);
        assert_eq!(sim.read(valid).unwrap(), 1);
        assert_eq!(sim.cycle(), 0);
        assert_eq!(sim.failure(), None);
    }
}

#[test]
fn repeated_settles_preserve_old_ram_and_only_committed_writes_survive() {
    let d = lower(
        r#"
cell Top<D: Domain>(clk: in Clock<D>, rst: in Reset<D>, addr: in UInt<3>,
                    v: in UInt<65>, q: out UInt<65>) {
    mem ram: [5] UInt<65>
    signal data: UInt<65>
    mem_read_sync(ram, clk, (addr eq addr), addr, data)
    mem_write(ram, clk, (addr eq addr), addr, v)
    q := data
}"#,
    );
    let mut sim = JitStepper::new(&d).unwrap();
    let addr = sim.port("addr").unwrap();
    let v = sim.port("v").unwrap();
    let q = sim.port("q").unwrap();
    assert!(sim.drive_word(v, 2, 0).is_err());
    for _ in 0..2 {
        sim.restart();
        sim.drive(addr, 4).unwrap();
        for (n, expected) in [(10, 0), (11, 10), (12, 11)] {
            sim.drive(v, 77).unwrap();
            sim.settle();
            sim.drive(v, n).unwrap();
            sim.drive_word(v, 1, u64::MAX).unwrap();
            sim.settle();
            sim.commit().unwrap();
            sim.settle();
            assert_eq!(sim.read(q).unwrap(), expected);
            assert_eq!(sim.read_word(q, 1).unwrap(), u64::from(expected != 0));
            assert!(sim.read_word(q, 2).is_err());
        }
    }
}

#[test]
fn host_driven_prefixes_match_seeded_trajectories_on_every_output_limb() {
    for case in ["SyncFifo-D8", "WideAluArray", "SimpleDualPortRam", "Fault"] {
        let (ir, top, params) = workload::fixture(case);
        let d = SimDesign::lower(&ir, top, &params).unwrap();
        let seed = 37;
        let oracle = JitProgram::new(&d).unwrap();
        let mut step = JitStepper::new(&d).unwrap();
        for cycle in 0..=12 {
            if cycle != 0 {
                let mut base = 0;
                for p in d.top_ports() {
                    let limbs = d.signal(p.signal).width.div_ceil(64);
                    if p.direction == HwDirection::In && p.name != "clk" {
                        for limb in 0..limbs {
                            let value = if p.name == "rst" {
                                u64::from(cycle == 1)
                            } else {
                                batch_stimulus_word(seed, 0, cycle, base, limb)
                            };
                            step.drive_word(p.signal, limb as usize, value).unwrap();
                        }
                    }
                    base += u64::from(limbs);
                }
                step.settle();
                step.commit().unwrap();
            }
            step.settle();
            let expected = oracle.run_trajectory(seed, 0, cycle);
            let mut actual = vec![];
            for p in d
                .top_ports()
                .iter()
                .filter(|p| p.direction == HwDirection::Out)
            {
                for limb in 0..d.signal(p.signal).width.div_ceil(64) {
                    actual.push(step.read_word(p.signal, limb as usize).unwrap());
                }
            }
            assert_eq!(actual, expected.outputs, "{case} at {cycle}");
            assert_eq!(step.failure(), expected.failure, "{case} at {cycle}");
        }
    }
}
