use super::super::{emit, load};
use super::Op;
use crate::{HwBinaryOp as B, fast_cpu::kernel::execute_scalar};
use std::{fs, os::unix::fs::PermissionsExt};

#[test]
fn reset_fast_path_and_self_hold_gating_match_scalar() {
    // Slots layout (N = 48):
    // 0: rst (1-bit)
    // 1: en0 (1-bit), 2: en1 (1-bit), 3: en2 (1-bit), 4: en3 (1-bit)
    // 5: csr_we (1-bit), 6: csr_addr (12-bit), 7: din (64-bit)
    // 8: check_ok (1-bit), 9: ram_we (1-bit), 10: ram_addr (3-bit)
    // State registers (outputs):
    // 11, 12: 1-enable active-high on en0
    // 13, 14: en1 active-high + (en1 == 0) active-low sharing guard en1
    // 15: 2-enable priority tree (en2 ? din : (en3 ? din^1 : old))
    // 16, 17: factored CSR write (csr_we & (csr_addr == 10 / 11))
    // 18: packed 4-byte merge (Bits merge:true) gated on en0
    // 19: narrow 8-bit masked reg gated on en2
    // 20: non-self-hold reg (en0 ? din : r11) -- MUST NOT be falsely gated!
    // 21, 22: cross-reading pair (en1 ? r22 : r21, en2 ? r21 : r22) -- tests WAR safety!
    // 23..31: scratch temporaries
    // 32..40: 8-entry RAM (Scatter target)
    const N: usize = 48;
    const T0: usize = 23;
    const T1: usize = 24;
    const T2: usize = 25;
    const T3: usize = 26;
    const T4: usize = 27;
    const T5: usize = 28;
    const T6: usize = 29;
    const T7: usize = 30;

    let mut ops = Vec::new();
    let push_rst_mux = |ops: &mut Vec<Op>, dst: usize, val: usize, rst_val: u64| {
        ops.push(Op::Const(T7, rst_val));
        ops.push(Op::Mux {
            dst,
            cond: 0,
            a: T7,
            b: val,
        });
    };

    // r11 = rst ? 0 : (en0 ? (din + 1) : r11)
    ops.push(Op::Const(T0, 1));
    ops.push(Op::Binary {
        dst: T1,
        a: 7,
        b: T0,
        op: B::Add,
        mask: u64::MAX,
    });
    ops.push(Op::Mux {
        dst: T2,
        cond: 1,
        a: T1,
        b: 11,
    });
    push_rst_mux(&mut ops, T6, T2, 0);
    // Defer final commit into 11..22 at end (mirroring real syl_edge).
    let mut next_vals = Vec::new();
    next_vals.push((11usize, T6));

    // Actually use dedicated next slots so earlier writes don't clobber live-ins during ops!
    ops.clear();
    next_vals.clear();
    // Use slots 40..48? Wait: N = 64 gives plenty of dedicated next-state temp slots!
    const M: usize = 64;
    const RAM_BASE: usize = 48;
    // Next-state staging slots: 32..44 (for regs 11..23)
    // r11 (en0 active-high)
    ops.push(Op::Const(T0, 1));
    ops.push(Op::Binary {
        dst: T1,
        a: 7,
        b: T0,
        op: B::Add,
        mask: u64::MAX,
    });
    ops.push(Op::Mux {
        dst: T2,
        cond: 1,
        a: T1,
        b: 11,
    });
    push_rst_mux(&mut ops, 32, T2, 0);

    // r12 (en0 active-high)
    ops.push(Op::Binary {
        dst: T1,
        a: 7,
        b: 12,
        op: B::BitXor,
        mask: u64::MAX,
    });
    ops.push(Op::Mux {
        dst: T2,
        cond: 1,
        a: T1,
        b: 12,
    });
    push_rst_mux(&mut ops, 33, T2, 7);

    // r13 (en1 active-high)
    ops.push(Op::Mux {
        dst: T2,
        cond: 2,
        a: 7,
        b: 13,
    });
    push_rst_mux(&mut ops, 34, T2, 0);

    // r14 (active-low via (en1 == 0) & 1)
    ops.push(Op::Const(T0, 0));
    ops.push(Op::Binary {
        dst: T1,
        a: 2,
        b: T0,
        op: B::Eq,
        mask: 1,
    });
    ops.push(Op::Mux {
        dst: T2,
        cond: T1,
        a: 14,
        b: 7,
    });
    push_rst_mux(&mut ops, 35, T2, 0x55);

    // r15 (2-enable priority tree: en2 ? din : (en3 ? (din ^ 0xff) : r15))
    ops.push(Op::Const(T0, 0xff));
    ops.push(Op::Binary {
        dst: T1,
        a: 7,
        b: T0,
        op: B::BitXor,
        mask: u64::MAX,
    });
    ops.push(Op::Mux {
        dst: T2,
        cond: 4,
        a: T1,
        b: 15,
    });
    ops.push(Op::Mux {
        dst: T3,
        cond: 3,
        a: 7,
        b: T2,
    });
    push_rst_mux(&mut ops, 36, T3, 0);

    // r16 (factored CSR write: csr_we & (csr_addr == 10))
    ops.push(Op::Const(T0, 10));
    ops.push(Op::Binary {
        dst: T1,
        a: 6,
        b: T0,
        op: B::Eq,
        mask: 1,
    });
    ops.push(Op::Binary {
        dst: T2,
        a: 5,
        b: T1,
        op: B::BitAnd,
        mask: 1,
    });
    ops.push(Op::Mux {
        dst: T3,
        cond: T2,
        a: 7,
        b: 16,
    });
    push_rst_mux(&mut ops, 37, T3, 0);

    // r17 (factored CSR write: csr_we & (csr_addr == 11))
    ops.push(Op::Const(T0, 11));
    ops.push(Op::Binary {
        dst: T1,
        a: 6,
        b: T0,
        op: B::Eq,
        mask: 1,
    });
    ops.push(Op::Binary {
        dst: T2,
        a: 5,
        b: T1,
        op: B::BitAnd,
        mask: 1,
    });
    ops.push(Op::Mux {
        dst: T3,
        cond: T2,
        a: 7,
        b: 17,
    });
    push_rst_mux(&mut ops, 38, T3, 0);

    // r18 (packed 4-byte field merge like pmpcfg, gated on en0)
    ops.push(Op::Copy(T4, 18));
    for byte in 0..4i32 {
        let shift = byte * 8;
        let mask = 0xffu64 << shift;
        ops.push(Op::Bits {
            dst: T0,
            source: 18,
            shift: -shift,
            mask: 0xff,
            merge: false,
        });
        ops.push(Op::Bits {
            dst: T1,
            source: 7,
            shift: -shift,
            mask: 0xff,
            merge: false,
        });
        ops.push(Op::Mux {
            dst: T2,
            cond: 1,
            a: T1,
            b: T0,
        });
        ops.push(Op::Bits {
            dst: T4,
            source: T2,
            shift,
            mask,
            merge: true,
        });
    }
    push_rst_mux(&mut ops, 39, T4, 0);

    // r19 (narrow 8-bit masked reg gated on en2)
    ops.push(Op::Mux {
        dst: T2,
        cond: 3,
        a: 7,
        b: 19,
    });
    ops.push(Op::Bits {
        dst: T3,
        source: T2,
        shift: 0,
        mask: 0xff,
        merge: false,
    });
    push_rst_mux(&mut ops, 40, T3, 0);

    // r20 (NOT self-hold: en0 ? din : r11)
    ops.push(Op::Mux {
        dst: T2,
        cond: 1,
        a: 7,
        b: 11,
    });
    push_rst_mux(&mut ops, 41, T2, 0);

    // r21 (reads r22 when en1=1), r22 (reads r21 when en2=1) -- cross-guard WAR safety!
    ops.push(Op::Mux {
        dst: T2,
        cond: 2,
        a: 22,
        b: 21,
    });
    push_rst_mux(&mut ops, 42, T2, 1);
    ops.push(Op::Mux {
        dst: T2,
        cond: 3,
        a: 21,
        b: 22,
    });
    push_rst_mux(&mut ops, 43, T2, 2);

    // Assertion (fires on both rst=0 and rst=1 when check_ok==0)
    ops.push(Op::Check(8, 42));

    // Scatter with enable-exclusive data computation
    ops.push(Op::Const(T0, 0x1234));
    ops.push(Op::Binary {
        dst: T5,
        a: 7,
        b: T0,
        op: B::Add,
        mask: u64::MAX,
    });
    ops.push(Op::Scatter {
        base: RAM_BASE,
        depth: 8,
        address: 10,
        data: T5,
        enable: 9,
    });

    // Final commit copies into state slots 11..=22
    for (idx, reg) in (11..=22).enumerate() {
        ops.push(Op::Copy(reg, 32 + idx));
    }

    let mut inputs = [0u64; M];
    for s in 0..=22 {
        inputs[s] = u64::MAX;
    }
    let mut outputs = [0u64; M];
    for s in 11..=22 {
        outputs[s] = u64::MAX;
    }
    let mut slot_masks = [u64::MAX; M];
    for s in [0, 1, 2, 3, 4, 5, 8, 9] {
        slot_masks[s] = 1;
    }
    slot_masks[6] = 0xfff;
    slot_masks[10] = 0x7;
    slot_masks[19] = 0xff;

    let mut c = emit::HEADER.to_owned();
    let words = emit::phase_with_masks(&mut c, "syl_edge", &ops, &inputs, &outputs, &slot_masks);
    assert_eq!(words, 0);
    assert!(
        c.contains("static __attribute__((noinline, cold, section(\".text.cold\"))) U syl_edge_cold("),
        "expected cold reset helper:\n{c}"
    );
    assert!(
        c.contains("if (__builtin_expect(p[0] != 0, 0)) return syl_edge_cold(p);"),
        "expected reset-zero fast path:\n{c}"
    );
    assert!(
        c.contains("/* aot-edge rst=0 gated-regs=11 "),
        "expected 11/12 registers gated (r20 excluded as non-self-hold):\n{c}"
    );

    let cache = tempfile::tempdir().unwrap();
    fs::set_permissions(cache.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let (library, _) = load(cache.path(), &c).unwrap();
    let edge = library.phase(c"syl_edge").unwrap();

    let mut actual = vec![0u64; M];
    let mut expected = vec![0u64; M];
    let mut rng = 0x9e37_79b9_7f4a_7c15u64;
    let mut next_u64 = || {
        rng ^= rng << 13;
        rng ^= rng >> 7;
        rng ^= rng << 17;
        rng
    };

    for step in 0..512usize {
        // Exercise rst = 1 -> 0 -> 1 -> 0 mid-run transitions!
        let rst = u64::from(step < 4 || (200..203).contains(&step) || step == 400);
        let en0 = next_u64() & 1;
        let en1 = next_u64() & 1;
        let en2 = next_u64() & 1;
        let en3 = next_u64() & 1;
        let csr_we = next_u64() & 1;
        let csr_addr = match next_u64() % 4 {
            0 => 10,
            1 => 11,
            _ => next_u64() & 0xfff,
        };
        let din = next_u64();
        let check_ok = u64::from(step % 37 != 1 && step != 201);
        let ram_we = next_u64() & 1;
        let ram_addr = next_u64() & 7;

        for p in [&mut actual, &mut expected] {
            p[0] = rst;
            p[1] = en0;
            p[2] = en1;
            p[3] = en2;
            p[4] = en3;
            p[5] = csr_we;
            p[6] = csr_addr;
            p[7] = din;
            p[8] = check_ok;
            p[9] = ram_we;
            p[10] = ram_addr;
        }
        let exp_fail = execute_scalar(&ops, &mut expected, false)
            .map_or(u64::MAX, |(_, id)| id as u64);
        // SAFETY: exact plane size M and live library handle.
        let act_fail = unsafe { edge(actual.as_mut_ptr()) };
        assert_eq!(act_fail, exp_fail, "failure mismatch at step {step}");
        for s in (11..=22).chain(RAM_BASE..RAM_BASE + 8) {
            assert_eq!(actual[s], expected[s], "slot {s} mismatch at step {step}");
        }
    }
    let _ = N;
}

#[test]
fn narrow_mask_without_slot_mask_rejects_unsound_gating() {
    // When slot_masks is empty (unknown upper bits), masking a register to 8 bits
    // must NOT be falsely gated because high bits of p[slot] may be non-zero!
    const N: usize = 8;
    let ops = vec![
        Op::Mux {
            dst: 4,
            cond: 0,
            a: 1,
            b: 2,
        },
        Op::Bits {
            dst: 2,
            source: 4,
            shift: 0,
            mask: 0xff,
            merge: false,
        },
    ];
    let mut inputs = [0u64; N];
    inputs[0] = u64::MAX;
    inputs[1] = u64::MAX;
    inputs[2] = u64::MAX;
    let mut outputs = [0u64; N];
    outputs[2] = u64::MAX;
    let mut c = emit::HEADER.to_owned();
    emit::phase(&mut c, "syl_edge", &ops, &inputs, &outputs);
    let cache = tempfile::tempdir().unwrap();
    fs::set_permissions(cache.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let (library, _) = load(cache.path(), &c).unwrap();
    let edge = library.phase(c"syl_edge").unwrap();

    let mut actual = [0u64; N];
    actual[0] = 0; // enable = 0
    actual[1] = 0x99;
    actual[2] = 0xdead_beef_0000_00ab; // non-zero high bits!
    let mut expected = actual;
    assert_eq!(execute_scalar(&ops, &mut expected, false), None);
    // SAFETY: exact plane size N and live library handle.
    assert_eq!(unsafe { edge(actual.as_mut_ptr()) }, u64::MAX);
    assert_eq!(actual[2], 0xab);
    assert_eq!(actual[2], expected[2]);
}
