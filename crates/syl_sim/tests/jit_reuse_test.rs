#[path = "../examples/fixtures/compile_test.rs"]
mod source;

use syl_sim::{JitStepOptions, JitStepper, SimDesign};

#[test]
fn request_cut_preserves_unobserved_bits_and_invalidates_on_dependency_changes() {
    let ir = source::compile(&[(
        "feedback",
        r#"
cell Top<D: Domain>(clk: in Clock<D>, rst: in Reset<D>, x: in UInt<64>, y: in UInt<64>,
                    reply: in UInt<64>, fault: in Bit, valid: out Bit, result: out UInt<64>,
                    stored: out UInt<64>) {
    signal quotient: UInt<64> := x / y
    signal data: UInt<64> := quotient + reply
    reg q: UInt<64> reset(rst, 0)
    next q := data
    valid := select priority { fault => 0, default => quotient[0], }
    result := data
    stored := q
}"#,
    )]);
    let d = SimDesign::lower(&ir, "Top", &Default::default()).unwrap();
    let mut full = JitStepper::new(&d).unwrap();
    let [x, y, reply, fault, valid, result, stored] =
        ["x", "y", "reply", "fault", "valid", "result", "stored"].map(|n| full.port(n).unwrap());
    for optimized in [false, true] {
        let options = JitStepOptions {
            reuse: true,
            lazy: optimized,
            dedup: optimized,
            writeback: optimized,
            count_arithmetic: true,
            ..Default::default()
        };
        assert!(JitStepper::with_options(&d, None, options).is_err());
        assert!(
            JitStepper::with_options(
                &d,
                Some(&[valid]),
                JitStepOptions {
                    sparse: true,
                    ..options
                }
            )
            .is_err()
        );
        let mut cut = JitStepper::with_options(&d, Some(&[valid]), options).unwrap();
        full.restart();
        for sim in [&mut full, &mut cut] {
            sim.drive(x, 30).unwrap();
            sim.drive(y, 2).unwrap();
            sim.settle_requests();
            assert_eq!(sim.read(valid).unwrap(), 1);
            sim.drive(reply, 7).unwrap();
            sim.drive(x, 30).unwrap();
            sim.settle();
            assert_eq!(sim.read(result).unwrap(), 22);
            assert_eq!(sim.read(stored).unwrap(), 0);
            sim.commit().unwrap();
        }
        assert_eq!(cut.arithmetic_counts()[2], 1);
        assert_eq!(cut.reuse_counts(), (1, 0));
        for (port, value, expected_valid, expected_result) in [
            (fault, 1, 0, 22),
            (fault, 0, 1, 22),
            (x, 62, 1, 38),
            (y, 0, 0, 7),
            (reply, 2, 0, 2),
        ] {
            for sim in [&mut full, &mut cut] {
                sim.settle_requests();
                sim.drive(port, value).unwrap();
                sim.settle();
                assert_eq!(sim.read(valid).unwrap(), expected_valid);
                assert_eq!(sim.read(result).unwrap(), expected_result);
                assert_eq!(sim.read(stored).unwrap(), 22);
                sim.settle();
                assert_eq!(sim.read(result).unwrap(), expected_result);
            }
        }
        assert_eq!(cut.reuse_counts(), (2, 4));
        cut.settle_requests();
        cut.restart();
        cut.settle();
        assert_eq!(cut.reuse_counts(), (0, 0));
        assert_eq!(cut.read(stored).unwrap(), 0);
    }
}

#[test]
fn request_ram_reads_are_refreshed_after_each_edge_and_feed_assertions() {
    let ir = source::compile(&[(
        "memory",
        r#"
cell Top<D: Domain>(clk: in Clock<D>, rst: in Reset<D>, en: in Bit,
                    addr: in UInt<2>, reply: in UInt<8>,
                    req: out UInt<8>, result: out UInt<8>) {
    mem ram: [4] UInt<8>
    mem_write(ram, clk, en, addr, reply)
    signal old: UInt<8> := ram[addr]
    req := old
    result := old xor reply
    assert(not (old eq 12))
}"#,
    )]);
    let d = SimDesign::lower(&ir, "Top", &Default::default()).unwrap();
    let mut full = JitStepper::new(&d).unwrap();
    let [en, addr, reply, req, result] =
        ["en", "addr", "reply", "req", "result"].map(|n| full.port(n).unwrap());
    let mut cut = JitStepper::with_options(
        &d,
        Some(&[req]),
        JitStepOptions {
            reuse: true,
            ..Default::default()
        },
    )
    .unwrap();
    for (index, (word, expected)) in [(10, 0), (12, 10), (15, 12), (5, 15)]
        .into_iter()
        .enumerate()
    {
        for sim in [&mut full, &mut cut] {
            sim.drive(en, 1).unwrap();
            sim.drive(addr, 3).unwrap();
            sim.settle_requests();
            assert_eq!(sim.read(req).unwrap(), expected);
            sim.drive(reply, word).unwrap();
            sim.settle();
            assert_eq!(sim.read(result).unwrap(), expected ^ word);
            sim.commit().unwrap();
            assert_eq!(
                sim.failure(),
                (index >= 2).then_some((3, syl_sim::AssertId(0)))
            );
        }
    }
    assert_eq!(cut.reuse_counts(), (4, 0));
}
