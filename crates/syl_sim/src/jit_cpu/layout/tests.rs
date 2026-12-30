use super::*;
use crate::fast_cpu::kernel::execute_scalar;

fn binary(dst: usize, a: usize, b: usize, op: B, mask: u64) -> Op {
    Op::Binary {
        dst,
        a,
        b,
        op,
        mask,
    }
}

fn check(ops: &[Op]) -> Vec<Op> {
    let rewritten = dedup(ops, &[u64::MAX; 32]);
    for seed in 0..32u64 {
        let mut original = [0u64; 32];
        for (i, x) in original.iter_mut().enumerate() {
            *x = seed.wrapping_add(i as u64).wrapping_mul(0x9e3779b97f4a7c15);
        }
        original[0] = seed % 6;
        original[1] = seed % 2;
        let mut actual = original;
        let expected = execute_scalar(ops, &mut original, false);
        assert_eq!(execute_scalar(&rewritten, &mut actual, false), expected);
        assert_eq!(actual, original);
    }
    rewritten
}

#[test]
fn siblings_share_pure_cones_until_a_temporary_is_reused() {
    let ops = [
        binary(4, 2, 3, B::Add, 255),
        binary(5, 4, 2, B::Sub, 255),
        Op::Copy(6, 3),
        binary(7, 6, 2, B::Add, 255),
        binary(8, 7, 2, B::Sub, 255),
        binary(9, 2, 7, B::Sub, 255),
        binary(10, 3, 2, B::Add, 127),
        Op::Const(7, 0),
        Op::Const(4, 1),
        binary(11, 2, 3, B::Add, 255),
        Op::Const(2, 255),
        binary(12, 2, 3, B::Add, 255),
    ];
    let result = check(&ops);
    assert_eq!(result[3], Op::Copy(7, 4));
    assert_eq!(result[4], Op::Copy(8, 5));
    assert_eq!(&result[5..], &ops[5..]);
}

#[test]
fn prior_bits_width_ram_versions_and_assertion_ids_are_distinct() {
    let merge = |dst| Op::Bits {
        dst,
        source: 3,
        shift: 1,
        mask: 14,
        merge: true,
    };
    let signed = |dst, width| Op::SignedBinary {
        dst,
        a: 2,
        b: 3,
        op: B::Lt,
        width,
    };
    let read = |dst| Op::Gather {
        dst,
        base: 28,
        depth: 4,
        address: 0,
    };
    let ops = [
        merge(4),
        merge(5),
        signed(6, 8),
        signed(7, 9),
        read(8),
        Op::Scatter {
            base: 28,
            depth: 4,
            address: 0,
            data: 4,
            enable: 1,
        },
        read(9),
        Op::Check(1, 4),
        Op::Check(1, 2),
        Op::Stop,
    ];
    assert_eq!(check(&ops), ops);
}
