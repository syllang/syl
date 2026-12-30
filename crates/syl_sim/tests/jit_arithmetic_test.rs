#[path = "../examples/fixtures/compile_test.rs"]
mod fixture;

use syl_sim::{JitStepper, SimDesign};

fn compile(source: &str) -> JitStepper {
    let d = SimDesign::lower(
        &fixture::compile(&[("probe", source)]),
        "Top",
        &Default::default(),
    )
    .unwrap();
    JitStepper::new(&d).unwrap()
}

#[test]
fn zero_literal_does_not_alias_input_state_or_ram() {
    let mut sim = compile(
        r#"
cell Top(clk: in Clock, x: in UInt<64>, addr: in UInt<1>,
         live: out UInt<64>, prev: out UInt<64>, old: out UInt<64>) {
    mem words: [2] UInt<64>
    mem_write(words, clk, 1, addr, x)
    old := words[addr]
    reg q: UInt<64>
    next q := select priority { x eq 0 => 0, default => x, }
    prev := q
    live := x + UInt<64>(0) * x
}"#,
    );
    let x = sim.port("x").unwrap();
    let addr = sim.port("addr").unwrap();
    let live = sim.port("live").unwrap();
    let prev = sim.port("prev").unwrap();
    let old = sim.port("old").unwrap();
    for _ in 0..2 {
        sim.restart();
        let mut last = 0;
        let mut ram = [0; 2];
        for (i, data) in [5, u64::MAX, 0, 42, 0].into_iter().enumerate() {
            sim.drive(x, data).unwrap();
            sim.drive(addr, (i % 2) as u64).unwrap();
            sim.settle();
            assert_eq!(sim.read(live).unwrap(), data);
            assert_eq!(sim.read(prev).unwrap(), last);
            assert_eq!(sim.read(old).unwrap(), ram[i % 2]);
            sim.commit().unwrap();
            ram[i % 2] = data;
            last = data;
        }
    }
}
