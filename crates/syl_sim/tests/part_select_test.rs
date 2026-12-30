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
