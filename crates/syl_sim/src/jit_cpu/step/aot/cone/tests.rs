use super::super::{emit, load};
use super::{MIN_WORK, Op, Plan};
use crate::{HwBinaryOp as B, fast_cpu::kernel::execute_scalar};
use std::{fs, os::unix::fs::PermissionsExt};

const N: usize = 32;
fn chain(ops: &mut Vec<Op>, dst: usize, start: usize) {
    ops.push(Op::Copy(dst, start));
    for i in 0..MIN_WORK {
        ops.push(Op::Binary {
            dst,
            a: dst,
            b: 5,
            op: if i % 2 == 0 { B::Mul } else { B::Add },
            mask: u64::MAX,
        });
    }
}

fn evaluate(ops: &[Op], published: &[usize], gates: usize) {
    let inputs = [u64::MAX; N];
    let mut outputs = [0; N];
    for &slot in published {
        outputs[slot] = u64::MAX;
    }
    let mut c = emit::HEADER.to_owned();
    super::write_header(&mut c);
    let words = emit::phase(&mut c, "syl_full", ops, &inputs, &outputs);
    assert_eq!(c.matches("=0; if (").count(), gates);
    assert!(c.contains("/* aot-cone depth=3 min-work=64 */\n"));
    assert!(c.ends_with(&format!("/* aot-cone phase=syl_full guards={gates} */\n")));
    let cache = tempfile::tempdir().unwrap();
    fs::set_permissions(cache.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let (library, _) = load(cache.path(), &c).unwrap();
    let phase = library.phase(c"syl_full").unwrap();
    for seed in 0..256u64 {
        let mut actual = std::array::from_fn::<_, N, _>(|i| {
            seed.wrapping_add(i as u64).wrapping_mul(0x851374a5ac59ff21)
        });
        actual[0] = seed & 3;
        actual[1] = seed >> 2 & 3;
        actual[2] = seed >> 4 & 3;
        actual[3] = seed >> 6;
        actual[5] |= 1;
        let mut expected = actual;
        let mut actual = actual.to_vec();
        actual.resize(N + words, 0);
        assert_eq!(execute_scalar(ops, &mut expected, false), None);
        // SAFETY: every address lies within the plane and its emitted suffix and library is live.
        assert_eq!(unsafe { phase(actual.as_mut_ptr()) }, u64::MAX);
        for &slot in published {
            assert_eq!(actual[slot], expected[slot], "seed={seed} slot={slot}");
        }
        for slot in 24..28 {
            assert_eq!(actual[slot], expected[slot]);
        }
    }
}

#[test]
fn exclusive_mux_arms_nested_predicates_versions_and_old_merge() {
    let mut ops = vec![Op::Gather {
        dst: 7,
        base: 24,
        depth: 3,
        address: 3,
    }];
    chain(&mut ops, 8, 7);
    chain(&mut ops, 9, 4);
    ops.extend([
        Op::Mux {
            dst: 10,
            cond: 1,
            a: 8,
            b: 9,
        },
        Op::Bits {
            dst: 10,
            source: 2,
            shift: 8,
            mask: 0xff00,
            merge: true,
        },
        Op::Mux {
            dst: 11,
            cond: 0,
            a: 10,
            b: 6,
        },
    ]);
    // Reuse the same slots after the guarded values and publish the new versions.
    ops.extend([Op::Copy(8, 0), Op::Copy(9, 2)]);
    evaluate(&ops, &[8, 9, 11], 3);
}

#[test]
fn shared_definitions_and_gather_addresses_remain_available() {
    let mut ops = vec![];
    chain(&mut ops, 8, 4);
    ops.push(Op::Mux {
        dst: 9,
        cond: 0,
        a: 8,
        b: 7,
    });
    ops.push(Op::Mux {
        dst: 10,
        cond: 1,
        a: 7,
        b: 8,
    });
    evaluate(&ops, &[9, 10], 0);
    evaluate(&ops, &[8, 9], 0);
    let mut address = vec![];
    chain(&mut address, 8, 2);
    address.push(Op::Gather {
        dst: 9,
        base: 24,
        depth: 4,
        address: 8,
    });
    address.push(Op::Mux {
        dst: 10,
        cond: 0,
        a: 9,
        b: 7,
    });
    evaluate(&address, &[10], 0);
}

#[test]
fn boolean_shortcuts_distinguish_truth_from_low_bit() {
    let mut ops = vec![];
    for (i, op) in [B::AndAnd, B::OrOr, B::BitAnd, B::BitOr]
        .into_iter()
        .enumerate()
    {
        chain(&mut ops, 8, 4 + i);
        // A single-bit rhs ensures scalar and masked bitwise results agree.
        ops.push(Op::Bits {
            dst: 8,
            source: 8,
            shift: 0,
            mask: 1,
            merge: false,
        });
        ops.push(Op::Binary {
            dst: 12 + i,
            a: 0,
            b: 8,
            op,
            mask: 1,
        });
        ops.push(Op::Bits {
            dst: 12 + i,
            source: 12 + i,
            shift: 0,
            mask: 1,
            merge: false,
        });
    }
    evaluate(&ops, &[12, 13, 14, 15], 4);
    for op in [B::BitAnd, B::BitOr] {
        let mut wider = vec![];
        chain(&mut wider, 8, 4);
        wider.push(Op::Binary {
            dst: 9,
            a: 0,
            b: 8,
            op,
            mask: u64::MAX,
        });
        evaluate(&wider, &[9], 0);
    }
}

#[test]
fn never_partition_effectful_phases() {
    let mut ops = vec![];
    chain(&mut ops, 8, 4);
    ops.push(Op::Mux {
        dst: 9,
        cond: 0,
        a: 8,
        b: 7,
    });
    let inputs = std::array::from_fn::<_, N, _>(|s| s + 1);
    let mut outputs = [0; N];
    outputs[9] = u64::MAX;
    assert!(Plan::new(&ops, &inputs, &outputs).is_some());
    for effect in [
        Op::Check(0, 0),
        Op::Stop,
        Op::Scatter {
            base: 24,
            depth: 4,
            address: 1,
            data: 8,
            enable: 0,
        },
    ] {
        ops.push(effect);
        assert!(Plan::new(&ops, &inputs, &outputs).is_none());
        ops.pop();
    }
}

#[test]
fn deep_conditions_collapse_without_losing_inner_selections() {
    let mut ops = vec![];
    chain(&mut ops, 8, 4);
    for cond in [0, 1, 2, 3, 0, 1] {
        ops.push(Op::Mux {
            dst: 8,
            cond,
            a: 8,
            b: 6,
        });
    }
    evaluate(&ops, &[8], super::MAX_DEPTH);
}
