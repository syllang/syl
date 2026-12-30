#[path = "../examples/fixtures/compile_test.rs"]
mod fixture;

use syl_sim::{JitStepOptions, JitStepper, SimDesign};

fn design(top: &str) -> SimDesign {
    let source = include_str!("lazy_arithmetic_test.syl");
    SimDesign::lower(
        &fixture::compile(&[("arithmetic", source)]),
        top,
        &Default::default(),
    )
    .unwrap()
}

fn build(d: &SimDesign, lazy: bool) -> JitStepper {
    let options = JitStepOptions {
        lazy,
        count_arithmetic: true,
        ..Default::default()
    };
    JitStepper::with_options(d, None, options).unwrap()
}

fn settle(sim: &mut JitStepper, inputs: &[(&str, u64)]) {
    for &(name, value) in inputs {
        sim.drive(sim.port(name).unwrap(), value).unwrap();
    }
    sim.settle();
}

fn read(sim: &JitStepper, name: &str) -> u64 {
    sim.read(sim.port(name).unwrap()).unwrap()
}

#[test]
fn mutually_exclusive_arithmetic_counts_shared_uses_and_extrema() {
    let d = design("Arithmetic");
    let mut full = build(&d, false);
    let mut lazy = build(&d, true);
    let mut plain = JitStepper::with_options(
        &d,
        None,
        JitStepOptions {
            lazy: true,
            ..Default::default()
        },
    )
    .unwrap();
    let mut seed = 937u64;
    for i in 0..72 {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
        let (x, y) = match i {
            0 => (1 << 63, u64::MAX),
            1 => (u64::MAX, 0),
            2 => (0, 0),
            3 => (u64::MAX, u64::MAX),
            _ => (seed, seed.rotate_left(13)),
        };
        for mode in 0..8 {
            for tap in [0, 1] {
                let inputs = [("x", x), ("y", y), ("mode", mode), ("tap", tap)];
                full.restart();
                lazy.restart();
                for sim in [&mut full, &mut lazy, &mut plain] {
                    settle(sim, &inputs);
                }
                for out in ["result", "observed", "signed_value"] {
                    assert_eq!(read(&lazy, out), read(&full, out), "{inputs:?} {out}");
                    assert_eq!(read(&plain, out), read(&full, out), "{inputs:?} {out}");
                }
                assert_eq!(plain.arithmetic_counts(), [0; 4]);
                let baseline = full.arithmetic_counts();
                assert!(baseline[0] >= 1 && baseline[1] >= 1);
                assert_eq!(&baseline[2..], &[2, 2]);
                let [mul, high, div, rem] = lazy.arithmetic_counts();
                if mode > 1 {
                    assert_eq!([mul, high], [0, 0]);
                }
                assert_eq!(div, u64::from(mode == 2 || tap == 1) + u64::from(mode == 4));
                assert_eq!(rem, u64::from(mode == 3 || mode == 5));
                if mode == 4 && i == 0 {
                    assert_eq!(read(&lazy, "signed_value"), 1 << 63);
                }
            }
        }
    }
}

#[test]
fn disabled_write_and_reset_preserve_ram_and_independent_assertion() {
    let d = design("Storage");
    let mut full = build(&d, false);
    let mut lazy = build(&d, true);
    // Reset affects the register only. With enable low the assertion still
    // observes the remainder and both paths must report edge 3.
    for (i, (rst, en, irq, x, y)) in [
        (0, 1, 1, 8, 2),
        (1, 1, 0, 8, 3),
        (1, 0, 1, 7, 3),
        (0, 0, 1, 9, 2),
        (1, 1, 1, 3, 0),
        (1, 0, 1, 0, 1),
    ]
    .into_iter()
    .enumerate()
    {
        let inputs = [("rst", rst), ("en", en), ("irq", irq), ("x", x), ("y", y)];
        for sim in [&mut full, &mut lazy] {
            settle(sim, &inputs);
        }
        for out in ["q", "saved", "path"] {
            assert_eq!(read(&full, out), read(&lazy, out));
        }
        if i == 1 {
            assert_eq!(read(&lazy, "q"), 41);
        }
        if i == 2 {
            assert_eq!(read(&lazy, "saved"), 16);
            assert_eq!(read(&lazy, "q"), 2);
        }
        let before = lazy.arithmetic_counts();
        full.commit().unwrap();
        lazy.commit().unwrap();
        let after = lazy.arithmetic_counts();
        assert_eq!(after[0] - before[0], en);
        assert_eq!(after[2] - before[2], rst & en);
        assert_eq!(full.failure(), lazy.failure());
        assert_eq!(lazy.failure().map(|f| f.0), (i >= 2).then_some(3));
    }
    lazy.restart();
    assert_eq!(lazy.arithmetic_counts(), [0; 4]);
    assert_eq!(lazy.failure(), None);
}

#[test]
fn predicate_depending_on_arithmetic_cannot_guard_its_own_definition() {
    let d = design("Feedback");
    let mut lazy = build(&d, true);
    for (x, y, expected) in [(3, 4, 12), (4, 3, 1), (7, 0, 0)] {
        settle(&mut lazy, &[("x", x), ("y", y)]);
        assert_eq!(read(&lazy, "z"), expected);
    }
    assert_eq!(lazy.arithmetic_counts()[2], 3);
}

#[test]
fn second_settle_reselects_after_response_and_after_restart() {
    let d = design("Arithmetic");
    let mut full = JitStepper::new(&d).unwrap();
    let result = full.port("result").unwrap();
    for sparse in [false, true] {
        let options = JitStepOptions {
            lazy: true,
            count_arithmetic: true,
            dedup: true,
            sparse,
            bits: sparse,
            ..Default::default()
        };
        let mut candidate = JitStepper::with_options(&d, Some(&[result]), options).unwrap();
        for i in 0..48 {
            if i == 23 {
                candidate.restart();
                full.restart();
            }
            for sim in [&mut full, &mut candidate] {
                for (name, value) in [
                    ("x", u64::MAX - i),
                    ("y", i % 4),
                    ("mode", i % 8),
                    ("tap", i % 2),
                ] {
                    sim.drive(sim.port(name).unwrap(), value).unwrap();
                }
                sim.settle_requests();
            }
            assert_eq!(read(&candidate, "result"), read(&full, "result"));
            for sim in [&mut full, &mut candidate] {
                settle(sim, &[("mode", 7 - i % 8), ("tap", 1 - i % 2)]);
            }
            for out in ["result", "observed", "signed_value"] {
                assert_eq!(
                    read(&candidate, out),
                    read(&full, out),
                    "sparse={sparse} i={i} {out}"
                );
            }
        }
    }
}
