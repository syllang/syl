#[path = "../examples/fixtures/compile_test.rs"]
mod source;
use syl_sim::*;

#[test]
fn settled_wires_survive_feedback_but_rising_clock_is_resampled() {
    let ir = source::compile(&[(
        "clock",
        r#"
cell Top<D: Domain>(clk: in Clock<D>, rst: in Reset<D>, en: in Bit,
                    addr: in UInt<2>, reply: in UInt<8>, y: out Bit,
                    stored: out Bit, req: out UInt<8>, result: out UInt<8>) {
    mem ram: [4] UInt<8>
    mem_write(ram, clk, en, addr, reply)
    signal old: UInt<8> := ram[addr]
    reg sampled: Bit reset(rst, 0)
    next sampled := en
    y := en
    stored := sampled
    req := old
    result := old xor reply
    assert(not (old eq 12))
    assert(not (reply eq 15))
}"#,
    )]);
    for source_name in ["clk", "y"] {
        let mut d = SimDesign::lower(&ir, "Top", &Default::default()).unwrap();
        let [clk, y, en, addr, reply, req, stored, result] =
            ["clk", "y", "en", "addr", "reply", "req", "stored", "result"].map(|name| {
                d.top_ports()
                    .iter()
                    .find(|p| p.name == name)
                    .unwrap()
                    .signal
            });
        let read = |signal| {
            SimExpr::Read(SimTarget {
                signal,
                selectors: vec![],
            })
        };
        d.comb
            .iter_mut()
            .find(|a| a.target.signal == y)
            .unwrap()
            .value = read(clk);
        d.regs[0].next = read(if source_name == "clk" { clk } else { y });
        assert!(FastProgram::new(&d).unwrap().clock_used_in_comb);
        for options in [
            JitStepOptions::default(),
            JitStepOptions {
                reuse: true,
                ..Default::default()
            },
            JitStepOptions {
                sparse: true,
                bits: true,
                pending: true,
                ..Default::default()
            },
        ] {
            let mut sim = JitStepper::with_options(&d, Some(&[req]), options).unwrap();
            for _ in 0..2 {
                sim.restart();
                assert_eq!(sim.failure(), None);
                sim.drive(en, 1).unwrap();
                sim.drive(addr, 3).unwrap();
                for (index, (word, old)) in [(10, 0), (12, 10), (15, 12), (9, 15)]
                    .into_iter()
                    .enumerate()
                {
                    sim.drive(reply, 1).unwrap();
                    sim.settle_requests();
                    assert_eq!(sim.read(req).unwrap(), old);
                    sim.drive(reply, word).unwrap();
                    assert!(sim.commit().is_err());
                    sim.settle();
                    assert_eq!(sim.read(result).unwrap(), old ^ word);
                    assert_eq!(sim.read(y).unwrap(), 0);
                    assert_eq!(sim.read(stored).unwrap(), u64::from(index != 0));
                    sim.commit().unwrap();
                    assert_eq!(sim.failure(), (index >= 2).then_some((3, AssertId(0))));
                }
            }
        }
    }
}
