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

#[test]
fn multi_region_single_and_multi_key_memos_and_partial_invalidation() {
    // 3 disjoint regions:
    // - Region A: 1 key (p[1]), 80 ops
    // - Region B: 2 keys (p[2], p[3]), 220 ops (triggers cold outlining!)
    // - Region C: 4 keys (p[4..8]), 90 ops
    // Combined with a dynamic Gather from p[24..28].
    const M: usize = 32;
    let mut ops = vec![Op::Gather {
        dst: 15,
        base: 24,
        depth: 4,
        address: 0,
    }];
    // Cone A (1 key: slot 1)
    ops.push(Op::Copy(10, 1));
    for k in 0..80u64 {
        ops.push(Op::Const(16, k * 3 + 1));
        ops.push(Op::Binary {
            dst: 10,
            a: 10,
            b: 16,
            op: if k % 2 == 0 { B::Add } else { B::BitXor },
            mask: u64::MAX,
        });
    }
    // Cone B (2 keys: slots 2, 3; > 200 work so cold helper is outlined)
    ops.push(Op::Binary {
        dst: 11,
        a: 2,
        b: 3,
        op: B::Add,
        mask: u64::MAX,
    });
    for k in 0..220u64 {
        ops.push(Op::Binary {
            dst: 11,
            a: 11,
            b: if k % 2 == 0 { 2 } else { 3 },
            op: if k % 3 == 0 { B::BitXor } else { B::Add },
            mask: u64::MAX,
        });
    }
    // Cone C (4 keys: slots 4, 5, 6, 7)
    ops.push(Op::Binary {
        dst: 12,
        a: 4,
        b: 5,
        op: B::Add,
        mask: u64::MAX,
    });
    ops.push(Op::Binary {
        dst: 12,
        a: 12,
        b: 6,
        op: B::BitXor,
        mask: u64::MAX,
    });
    ops.push(Op::Binary {
        dst: 12,
        a: 12,
        b: 7,
        op: B::Add,
        mask: u64::MAX,
    });
    for k in 0..90u64 {
        ops.push(Op::Binary {
            dst: 12,
            a: 12,
            b: 4 + (k as usize % 4),
            op: if k % 2 == 0 { B::Add } else { B::BitXor },
            mask: u64::MAX,
        });
    }
    // Combine all 3 cones with Gather result into slot 20
    ops.push(Op::Binary {
        dst: 20,
        a: 10,
        b: 11,
        op: B::BitXor,
        mask: u64::MAX,
    });
    ops.push(Op::Binary {
        dst: 20,
        a: 20,
        b: 12,
        op: B::Add,
        mask: u64::MAX,
    });
    ops.push(Op::Binary {
        dst: 20,
        a: 20,
        b: 15,
        op: B::BitXor,
        mask: u64::MAX,
    });

    let mut outputs = [0u64; M];
    outputs[20] = u64::MAX;
    let mut source = emit::HEADER.to_owned();
    let words = emit::phase(&mut source, "syl_full", &ops, &[u64::MAX; M], &outputs);
    assert!(
        source.contains("regions=3 "),
        "expected 3 memo regions:\n{source}"
    );
    assert!(
        source.contains("__builtin_expect("),
        "expected __builtin_expect on memo hit check:\n{source}"
    );
    assert!(
        source.contains("static __attribute__((noinline, section(\".text.hot\"))) void syl_full_memo_"),
        "expected outlined hot helper for narrow-key 220-op region:\n{source}"
    );
    // 1-key(3 words) + 2-key(4 words) + 4-key(6 words) = 13 words
    assert_eq!(words, 13, "unexpected memo words:\n{source}");

    let cache = tempfile::tempdir().unwrap();
    fs::set_permissions(cache.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let (library, _) = load(cache.path(), &source).unwrap();
    let full = library.phase(c"syl_full").unwrap();

    let mut p = vec![0u64; M + words + 1];
    p[M + words] = 0xfeed_face;
    let cases = [
        (0, 10, 20, 30, 40, 50, 60, 70, 100),
        (1, 10, 20, 30, 40, 50, 60, 70, 200), // all 3 hit!
        (2, 11, 20, 30, 40, 50, 60, 70, 300), // only Region A misses
        (3, 11, 21, 30, 40, 50, 60, 70, 400), // only Region B misses
        (0, 11, 21, 30, 40, 50, 60, 71, 500), // only Region C misses
    ];
    for round in 0..2 {
        p[..M + words].fill(0); // restart()
        for (addr, k1, k2, k3, k4, k5, k6, k7, mem_val) in cases {
            p[0] = addr;
            p[1] = k1;
            p[2] = k2;
            p[3] = k3;
            p[4] = k4;
            p[5] = k5;
            p[6] = k6;
            p[7] = k7;
            p[24 + addr as usize] = mem_val;
            let mut expected = p[..M].to_vec();
            assert_eq!(execute_scalar(&ops, &mut expected, false), None);
            // SAFETY: exact allocation M + words + sentinel and live library.
            assert_eq!(unsafe { full(p.as_mut_ptr()) }, u64::MAX);
            assert_eq!(p[20], expected[20], "round {round} addr {addr}");
            assert_eq!(p[M + words], 0xfeed_face);
        }
    }
}

#[test]
fn owned_child_scope_inside_memo_preserves_guards_and_parity() {
    // Mirrors the SystemCore RVC + 32-bit decoder pattern:
    // p[2] gates a >64-op child Mux arm on p[1], feeding a >64-op shared cone on {p[1], p[2]}.
    const M: usize = 16;
    let mut ops = vec![Op::Gather {
        dst: 6,
        base: 12,
        depth: 4,
        address: 3,
    }];
    // Child arm (only used when p[2] != 0)
    ops.push(Op::Copy(4, 1));
    for k in 0..70u64 {
        ops.push(Op::Const(7, k * 5 + 3));
        ops.push(Op::Binary {
            dst: 4,
            a: 4,
            b: 7,
            op: if k % 2 == 0 { B::Add } else { B::BitXor },
            mask: u64::MAX,
        });
    }
    ops.push(Op::Mux {
        dst: 5,
        cond: 2,
        a: 4,
        b: 1,
    });
    // Shared downstream decode ops on {p[1], p[2]}
    for k in 0..70u64 {
        ops.push(Op::Const(7, k * 7 + 1));
        ops.push(Op::Binary {
            dst: 5,
            a: 5,
            b: 7,
            op: if k % 2 == 0 { B::BitXor } else { B::Add },
            mask: u64::MAX,
        });
    }
    ops.push(Op::Binary {
        dst: 8,
        a: 5,
        b: 6,
        op: B::Add,
        mask: u64::MAX,
    });

    let mut outputs = [0u64; M];
    outputs[8] = u64::MAX;
    let mut source = emit::HEADER.to_owned();
    let words = emit::phase(&mut source, "syl_full", &ops, &[u64::MAX; M], &outputs);
    assert!(
        source.contains("keys=2 outputs=1"),
        "expected 2-key decoder memo enclosing child scope:\n{source}"
    );
    assert_eq!(words, 4);

    let cache = tempfile::tempdir().unwrap();
    fs::set_permissions(cache.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let (library, _) = load(cache.path(), &source).unwrap();
    let full = library.phase(c"syl_full").unwrap();

    let mut p = vec![0u64; M + words];
    for (k1, k2, mem) in [
        (0x1234, 0, 10),
        (0x1234, 0, 20),
        (0x1234, 1, 30),
        (0x1234, 1, 40),
        (0x5678, 1, 50),
        (0x5678, 0, 60),
    ] {
        p[1] = k1;
        p[2] = k2;
        p[3] = 0;
        p[12] = mem;
        let mut expected = p[..M].to_vec();
        assert_eq!(execute_scalar(&ops, &mut expected, false), None);
        // SAFETY: exact allocation M + words and live library.
        assert_eq!(unsafe { full(p.as_mut_ptr()) }, u64::MAX);
        assert_eq!(p[8], expected[8], "k1={k1} k2={k2} mem={mem}");
    }
}
