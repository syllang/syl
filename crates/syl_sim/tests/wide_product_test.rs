#[path = "fixtures/rtl_test.rs"]
mod rtl;
#[path = "../examples/fixtures/compile_test.rs"]
mod source;
use num_bigint::BigUint;
use std::fmt::Write;
use syl_sim::*;

const PRODUCTS: &str = include_str!("wide_product_test.syl");

fn mask(bits: usize) -> BigUint {
    (BigUint::from(1u8) << bits) - 1u8
}

// Bit-serial shift and add, independent of the reference engine's BigUint multiply.
fn product(a: &BigUint, b: &BigUint) -> BigUint {
    let mut out = BigUint::default();
    for i in 0..b.bits() {
        if b.bit(i) {
            out += a << i;
        }
    }
    out
}

fn oracle(mut a: BigUint, mut b: BigUint, mode: u64) -> [BigUint; 9] {
    match mode {
        0 => a = BigUint::default(),
        1 => {
            a = mask(192);
            b = mask(192);
        }
        2 => {
            a = BigUint::from(1u64 << 63);
            b = 1u8.into();
        }
        _ => {}
    }
    let p = product(&a, &b);
    let x = a.iter_u64_digits().next().unwrap_or_default();
    let y = b.iter_u64_digits().next().unwrap_or_default();
    let sx = i128::from(x as i64);
    let sy = i128::from(y as i64);
    let uu = u128::from(x) * u128::from(y);
    [
        &p & mask(64),
        &p & mask(65),
        product(&(&a >> 1usize), &(&b >> 3usize)) & mask(127),
        &p & mask(128),
        p.clone(),
        &p & mask(69),
        (uu >> 64).into(),
        (((sx * i128::from(y)) >> 64) as u64).into(),
        (((sx * sy) >> 64) as u64).into(),
    ]
}

#[test]
fn full_product_carries_signed_high_words_and_truncation() {
    let ir = source::compile(&[("products", PRODUCTS)]);
    let design = SimDesign::lower(&ir, "Products", &Default::default()).unwrap();
    let fast = FastProgram::new(&design).unwrap();
    let jit = JitProgram::new(&design).unwrap();
    let mut reference = Simulator::new(&design);
    let mut bench = String::from("module bench;\n");
    for p in design.top_ports() {
        let kind = if p.direction == HwDirection::In {
            "reg"
        } else {
            "wire"
        };
        writeln!(
            bench,
            "{kind} [{}:0] {};",
            design.signal(p.signal).width - 1,
            p.name
        )
        .unwrap();
    }
    bench.push_str("Products dut(.*); initial begin\n");
    assert_eq!(design.top_ports().len(), 12);
    let mut modes = 0u8;
    let mut cases = Vec::new();
    for seed in 0..256 {
        // Port offsets follow declaration order. The same seed drives the
        // JIT's one-cycle trajectory, both word kernels, four-state and RTL.
        let input = |base| {
            let mut n = BigUint::default();
            for i in 0..3 {
                n += BigUint::from(batch_stimulus_word(seed, 0, 1, base, i)) << (64 * i);
            }
            n
        };
        let mode = batch_stimulus_word(seed, 0, 1, 6, 0) & 7;
        modes |= 1 << mode;
        let inputs = [input(0), input(3), mode.into()];
        let expected = oracle(inputs[0].clone(), inputs[1].clone(), mode);
        let mut words = Vec::new();
        let mut stimulus = Vec::new();
        for (port, n) in design
            .top_ports()
            .iter()
            .zip(inputs.iter().chain(&expected))
        {
            let w = design.signal(port.signal).width;
            let name = &port.name;
            let mut digits = n.to_u64_digits();
            digits.resize(w.div_ceil(64) as usize, 0);
            if port.direction == HwDirection::In {
                let bits = format!("{n:0width$b}", width = w as usize);
                reference.drive(port.signal, bits.parse().unwrap()).unwrap();
                writeln!(bench, "{name} = {w}'h{n:x};").unwrap();
                stimulus.push((port.signal, digits));
            } else {
                if words.is_empty() {
                    reference.eval_comb().unwrap();
                    bench.push_str("#1;\n");
                }
                assert_eq!(
                    reference.read(port.signal).to_binary(),
                    format!("{n:0width$b}", width = w as usize),
                    "{name} seed {seed}"
                );
                writeln!(
                    bench,
                    "if ({name} !== {w}'h{n:x}) $fatal(1, \"{name} seed {seed}\");"
                )
                .unwrap();
                words.extend(digits);
            }
        }
        let result = jit.run_trajectory(seed, 0, 1);
        assert_eq!(result.failure, None);
        assert_eq!(result.outputs, words, "JIT seed {seed}");
        cases.push((stimulus, words));
    }
    assert_eq!(modes, 0xff);
    for lanes in [1, 7] {
        let mut sim = FastBatchCpuSimulator::new(&fast, cases.len(), lanes);
        sim.for_each_tile(1, |start, tile| {
            for lane in 0..tile.lanes() {
                for (id, digits) in &cases[start + lane].0 {
                    for (i, &digit) in digits.iter().enumerate() {
                        tile.input_word(&fast, *id, i)[lane] = digit;
                    }
                }
            }
            tile.eval_comb(&fast);
            for lane in 0..tile.lanes() {
                let mut actual = Vec::new();
                for port in design
                    .top_ports()
                    .iter()
                    .filter(|p| p.direction == HwDirection::Out)
                {
                    for i in 0..design.signal(port.signal).width.div_ceil(64) {
                        actual.push(tile.word(&fast, port.signal, i as usize)[lane]);
                    }
                }
                assert_eq!(actual, cases[start + lane].1, "tile {start} lane {lane}");
            }
        });
    }
    bench.push_str("$display(\"PASS\"); $finish; end endmodule\n");
    let sv = syl_emit::SystemVerilogBackend::new()
        .emit(ir.hwir().unwrap())
        .unwrap();
    rtl::replay(&sv, &bench);
}
