#[path = "../examples/fixtures/compile_test.rs"]
mod fixture;

use syl_sim::{JitStepper, SimDesign};

// Compute each output bit directly, independently of FastOp lowering. Two-state
// part-selects return zero above the source, including for a wide index.
fn expected(x: &[u64], low: usize, bits: usize, base: u64, too_large: bool, width: usize) -> u64 {
    if too_large || base >= bits as u64 {
        return 0;
    }
    let mut out = 0;
    for i in 0..width.min(bits - base as usize) {
        let bit = low + base as usize + i;
        out |= ((x[bit / 64] >> (bit % 64)) & 1) << i;
    }
    out
}

#[test]
fn adjacent_words_partial_tail_and_full_index_range() {
    let ir = fixture::compile(&[(
        "parts",
        r#"
cell Top(clk:in Clock,x:in UInt<257>,idx:in UInt<129>,
         a:out UInt<64>, b:out UInt<55>, c:out UInt<1>, d:out UInt<64>,
         e:out UInt<64>, f:out UInt<64>, old:out UInt<55>) {
    a := x[idx +: 64]
    b := x[200:40][idx +: 55]
    c := x[194:2][idx +: 1]
    d := x[70:6][idx +: 64]
    e := x[200:8][idx[5:0] +: 64]
    f := x[191:0][idx +: 64]
    reg q: UInt<55>
    next q := x[200:40][idx +: 55]
    old := q
}"#,
    )]);
    let d = SimDesign::lower(&ir, "Top", &Default::default()).unwrap();
    let full = JitStepper::new(&d).unwrap();
    let [x, idx, old, b] = ["x", "idx", "old", "b"].map(|name| full.port(name).unwrap());
    let mut steps = vec![full, JitStepper::with_requests(&d, &[b]).unwrap()];
    #[cfg(all(feature = "aot", target_os = "linux", target_pointer_width = "64"))]
    {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        for selection in [None, Some([b].as_slice())] {
            // SAFETY: private test-owned directory with trusted local compiler.
            steps.push(unsafe { JitStepper::with_aot(&d, selection, dir.path()) }.unwrap());
        }
    }
    for mut step in steps.drain(..) {
        for words in [
            [u64::MAX; 5],
            [1 << 63, 0x9876_5432_10fe_dcba, 1, 0x8f2c_5d07_5fb3_a748, 1],
        ] {
            step.restart();
            for (limb, &v) in words.iter().enumerate() {
                step.drive_word(x, limb, v).unwrap();
            }
            let mut saved = 0;
            for index in (0..=270u64).chain([1 << 32, 1 << 63, u64::MAX]) {
                for high in [0, 1, 2] {
                    step.drive_word(idx, 0, index).unwrap();
                    step.drive_word(idx, 1, u64::from(high == 1)).unwrap();
                    step.drive_word(idx, 2, u64::from(high == 2)).unwrap();
                    step.settle_requests();
                    let target = expected(&words, 40, 161, index, high != 0, 55);
                    assert_eq!(step.read(b).unwrap(), target);
                    step.settle();
                    assert_eq!(step.read(old).unwrap(), saved);
                    for (name, low, bits, width) in [
                        ("a", 0, 257, 64),
                        ("b", 40, 161, 55),
                        ("c", 2, 193, 1),
                        ("d", 6, 65, 64),
                        ("e", 8, 193, 64),
                        ("f", 0, 192, 64),
                    ] {
                        let (base, huge) = if name == "e" {
                            (index & 63, false)
                        } else {
                            (index, high != 0)
                        };
                        assert_eq!(
                            step.read(step.port(name).unwrap()).unwrap(),
                            expected(&words, low, bits, base, huge, width),
                            "{} index={index} high={high} port={name}",
                            step.backend()
                        );
                    }
                    step.commit().unwrap();
                    saved = target;
                }
            }
        }
    }
}

#[test]
fn resized_logical_shift_matches_simulator_and_keeps_adjacent_bits() {
    use syl_sim::{Simulator, Value};
    let ir = fixture::compile(&[(
        "parts",
        r#"
cell Top(clk:in Clock,x:in UInt<193>,idx:in UInt<129>,
         one:out UInt<64>, packed:out UInt<64>, widened:out UInt<64>,
         compound:out UInt<47>, plain:out UInt<65>) {
    one := truncate<64>(x >> idx)
    packed[63:59] := x[4:0]
    packed[58:4] := truncate<55>(x[179:19] >> idx)
    packed[3:0] := x[9:6]
    widened := zext<64>(truncate<7>(x >> idx))
    compound := truncate<47>((x xor (x >> 3)) >> idx)
    plain := truncate<65>(x >> idx)
}"#,
    )]);
    let d = SimDesign::lower(&ir, "Top", &Default::default()).unwrap();
    let mut baseline = Simulator::new(&d);
    let mut steps = vec![JitStepper::new(&d).unwrap()];
    #[cfg(all(feature = "aot", target_os = "linux", target_pointer_width = "64"))]
    {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        // SAFETY: private test-owned directory with trusted local compiler.
        steps.push(unsafe { JitStepper::with_aot(&d, None, dir.path()) }.unwrap());
    }
    let x = [0x9fb7_e13c_5a22_61afu64, 0x7231_570d_4ab8_cdef, u64::MAX, 1];
    let packed = |words: &[u64]| {
        Value::concat(
            &words
                .iter()
                .enumerate()
                .rev()
                .map(|(i, &n)| Value::from_u64(if i + 1 == words.len() { 1 } else { 64 }, n))
                .collect::<Vec<_>>(),
        )
        .unwrap()
    };
    baseline.drive_named("x", packed(&x)).unwrap();
    for base in [
        0,
        1,
        3,
        60,
        63,
        64,
        65,
        127,
        128,
        159,
        160,
        161,
        190,
        192,
        193,
        194,
        u64::MAX,
    ] {
        for idx in [[base, 0, 0], [base, 1, 0], [base, 0, 1]] {
            baseline.drive_named("idx", packed(&idx)).unwrap();
            baseline.eval_comb().unwrap();
            for step in &mut steps {
                for (name, words) in [("x", x.as_slice()), ("idx", idx.as_slice())] {
                    for (i, &n) in words.iter().enumerate() {
                        step.drive_word(step.port(name).unwrap(), i, n).unwrap();
                    }
                }
                step.settle();
                for name in ["one", "packed", "widened", "compound", "plain"] {
                    let value = baseline.read_named(name).unwrap();
                    let signal = step.port(name).unwrap();
                    for (i, word) in value.to_binary().as_bytes().rchunks(64).enumerate() {
                        let expected =
                            u64::from_str_radix(std::str::from_utf8(word).unwrap(), 2).unwrap();
                        assert_eq!(
                            step.read_word(signal, i).unwrap(),
                            expected,
                            "{} {idx:?} {name} limb {i}",
                            step.backend()
                        );
                    }
                }
            }
        }
    }
}
