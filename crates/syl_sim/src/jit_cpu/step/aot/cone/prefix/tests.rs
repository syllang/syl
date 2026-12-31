use super::super::super::{emit, load};
use super::Op;
use crate::{HwBinaryOp as B, fast_cpu::kernel::execute_scalar};
use std::{fs, os::unix::fs::PermissionsExt};

const N: usize = 16;

fn fixture() -> Vec<Op> {
    let mut ops = vec![
        Op::Gather {
            dst: 4,
            base: 12,
            depth: 4,
            address: 3,
        },
        Op::Bits {
            dst: 2,
            source: 1,
            mask: 0xff,
            shift: 0,
            merge: true,
        },
    ];
    for dst in [5, 6] {
        ops.push(Op::Copy(dst, 2));
        for _ in 0..40 {
            ops.push(Op::Binary {
                dst,
                a: dst,
                b: 1,
                op: if dst == 5 { B::Add } else { B::BitXor },
                mask: u64::MAX,
            });
        }
    }
    ops.extend([
        Op::Binary {
            dst: 7,
            a: 5,
            b: 6,
            op: B::BitXor,
            mask: u64::MAX,
        },
        Op::Copy(8, 7),
        Op::Mux {
            dst: 9,
            cond: 4,
            a: 8,
            b: 0,
        },
        Op::Binary {
            dst: 10,
            a: 9,
            b: 4,
            op: B::Add,
            mask: u64::MAX,
        },
    ]);
    ops
}

fn emit_phase(ops: &[Op], name: &str) -> (String, usize) {
    let mut source = emit::HEADER.to_owned();
    let mut outputs = [0; N];
    outputs[10] = u64::MAX;
    let words = emit::phase(&mut source, name, ops, &[u64::MAX; N], &outputs);
    (source, words)
}

#[test]
fn only_full_without_effects_can_reserve_storage() {
    let mut ops = fixture();
    for name in ["syl_requests", "syl_edge"] {
        let (c, n) = emit_phase(&ops, name);
        assert_eq!(n, 0);
        assert!(!c.contains("memo["));
    }
    for effect in [
        Op::Check(1, 3),
        Op::Stop,
        Op::Scatter {
            base: 12,
            depth: 4,
            address: 3,
            data: 9,
            enable: 1,
        },
    ] {
        ops.push(effect);
        assert_eq!(emit_phase(&ops, "syl_full").1, 0);
        ops.pop();
    }
    ops[1] = Op::Copy(2, 4);
    assert_eq!(emit_phase(&ops, "syl_full").1, 0);
}

#[test]
fn exact_keys_guarded_reads_feedback_and_independent_restart() {
    let ops = fixture();
    let (source, words) = emit_phase(&ops, "syl_full");
    assert_eq!(words, 4);
    assert!(source.contains("keys=2 outputs=1"));
    let cache = tempfile::tempdir().unwrap();
    fs::set_permissions(cache.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let (library, _) = load(cache.path(), &source).unwrap();
    let full = library.phase(c"syl_full").unwrap();
    let mut planes = [vec![0; N + words + 1], vec![0; N + words + 1]];
    for round in 0..2 {
        planes[0].fill(0);
        for (a, b, read) in [
            (1, 9, 0),
            (1, 9, 1),
            (1, 9, 7),
            (1, 1 << 63, 2),
            (1, 9, 2),
            (3, 9, 2),
            (3, 9, 0),
        ] {
            for (instance, p) in planes.iter_mut().enumerate() {
                p[0] = 99;
                p[1] = a + instance as u64;
                p[2] = b;
                p[12] = read;
                p[N + words] = u64::MAX;
                let old = p[N..].to_vec();
                let mut expected = p[..N].to_vec();
                assert_eq!(execute_scalar(&ops, &mut expected, false), None);
                // SAFETY: the generated function uses N words plus the emitted suffix.
                assert_eq!(unsafe { full(p.as_mut_ptr()) }, u64::MAX);
                assert_eq!(p[10], expected[10], "round {round}, instance {instance}");
                assert_eq!(p[N + words], u64::MAX);
                if cfg!(feature = "aot-cone") && read == 0 {
                    assert_eq!(&p[N..], old);
                } else {
                    assert_eq!(&p[N..N + 4], &[1, p[1], b, expected[7]]);
                }
            }
        }
    }
    // Mutate a private test suffix to make an otherwise invisible hit observable.
    let p = &mut planes[0];
    p[12] = 1;
    p[N + 3] = 1234;
    // SAFETY: same live library and exact allocation as above.
    unsafe {
        full(p.as_mut_ptr());
    }
    assert_eq!(p[10], 1235);
    p[2] ^= 1 << 63;
    // SAFETY: only an input word changed.
    unsafe {
        full(p.as_mut_ptr());
    }
    assert_ne!(p[N + 3], 1234);
}
