#[path = "../../../../examples/fixtures/compile_test.rs"]
mod source;
use super::{FastOp as Op, FastProgram, liveness, plan};
use crate::{SimDesign, fast_cpu::kernel::execute_scalar};

fn program(comb: Vec<Op>, edge: Vec<Op>) -> FastProgram {
    let ir = source::compile(&[("source", "cell Top(a: in Bit) -> q: Bit { q := a }")]);
    let design = SimDesign::lower(&ir, "Top", &Default::default()).unwrap();
    let mut p = FastProgram::new(&design).unwrap();
    p.clock = Some(0);
    p.clock_used_in_comb = true;
    p.slots = 16;
    p.signals = (0..10).map(|s| (s, 64)).collect();
    p.comb = comb;
    p.edge = edge;
    p
}

#[test]
fn unrelated_clock_forwarding_and_direct_edge_clock_do_not_replay_comb() {
    let p = program(
        vec![Op::Copy(2, 0), Op::Copy(3, 2), Op::Copy(4, 1)],
        vec![Op::Copy(5, 4), Op::Copy(6, 0)],
    );
    let mut inputs = [0; 16];
    inputs[5..7].fill(u64::MAX);
    let mut outputs = [0; 16];
    outputs[3] = 1;
    let ops = plan(&p, &mut inputs, &mut outputs);
    assert_eq!(ops, p.edge);
    assert_eq!(inputs[0], u64::MAX);
    assert_eq!(outputs[4], u64::MAX);
}

#[test]
fn high_replays_only_needed_versions_and_preserves_partial_words() {
    let p = program(
        vec![
            Op::Copy(10, 1),
            Op::Copy(2, 10),
            Op::Copy(10, 0),
            Op::Bits {
                dst: 3,
                source: 10,
                shift: 1,
                mask: 2,
                merge: false,
            },
            Op::Bits {
                dst: 3,
                source: 2,
                shift: 0,
                mask: 1,
                merge: true,
            },
            Op::Copy(4, 3),
            Op::Copy(10, 1),
            Op::Copy(5, 10),
            Op::Copy(6, 7),
            Op::Copy(7, 1),
        ],
        vec![
            Op::Copy(8, 4),
            Op::Check(5, 3),
            Op::Check(6, 1),
            Op::Copy(9, 7),
        ],
    );
    let mut inputs = [0; 16];
    inputs[8..10].fill(u64::MAX);
    let mut outputs = [0; 16];
    let edge = plan(&p, &mut inputs, &mut outputs);
    assert_eq!(outputs[2], 1);
    assert_eq!(outputs[5], u64::MAX);
    assert_eq!(outputs[7], 0);
    assert_eq!(outputs[10], 0);
    assert!(edge.contains(&Op::Copy(10, 0)));
    assert!(edge.contains(&Op::Copy(7, 1)));
    assert!(!edge.contains(&Op::Copy(10, 1)));
    let low = liveness::trace(p.comb.iter(), &mut outputs.clone());
    for x in 0..4 {
        for old in 0..2 {
            let mut initial = [0; 16];
            initial[1] = x;
            initial[7] = old;
            let mut high = initial;
            high[0] = 1;
            execute_scalar(&p.comb, &mut high, false);
            let expected = execute_scalar(&p.edge, &mut high, false);
            let mut settled = initial;
            execute_scalar(&low, &mut settled, false);
            for (i, mask) in outputs.iter().enumerate() {
                if *mask != 0 {
                    initial[i] = settled[i];
                }
            }
            initial[0] = 1;
            let failure = execute_scalar(&edge, &mut initial, false);
            assert_eq!(failure, expected);
            assert_eq!(initial[8..10], high[8..10]);
        }
    }
}
