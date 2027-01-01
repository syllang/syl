use super::{emit, load};
use crate::{
    HwBinaryOp as B,
    fast_cpu::kernel::{FastOp::*, execute_scalar},
};
use std::{fs, os::unix::fs::PermissionsExt};

#[test]
fn native_words_match_scalar_at_boundaries_and_reject_corruption() {
    let mut ops = vec![
        Const(2, u64::MAX),
        Bits {
            dst: 2,
            source: 0,
            shift: 4,
            mask: 0xff0,
            merge: true,
        },
        Copy(3, 2),
        Bits {
            dst: 2,
            source: 2,
            shift: -5,
            mask: 0x3f,
            merge: false,
        },
        MulHigh { dst: 4, a: 0, b: 1 },
        Mux {
            dst: 5,
            cond: 1,
            a: 2,
            b: 3,
        },
        Gather {
            dst: 6,
            base: 96,
            address: 1,
            depth: 3,
        },
        Scatter {
            base: 96,
            address: 1,
            depth: 3,
            data: 0,
            enable: 0,
        },
        Gather {
            dst: 7,
            base: 96,
            address: 1,
            depth: 3,
        },
        Check(0, 7),
        Stop,
        Check(1, 3),
    ];
    let mut dst = 8;
    for op in [
        B::Add,
        B::Sub,
        B::Mul,
        B::Div,
        B::Rem,
        B::Shl,
        B::Shr,
        B::Lt,
        B::LtEq,
        B::Gt,
        B::GtEq,
        B::Eq,
        B::NotEq,
        B::BitAnd,
        B::BitOr,
        B::BitXor,
        B::AndAnd,
        B::OrOr,
    ] {
        ops.push(Binary {
            dst,
            a: 0,
            b: 1,
            op,
            mask: u64::MAX,
        });
        dst += 1;
    }
    for width in [1, 7, 32, 63, 64] {
        for op in [B::Div, B::Rem, B::AShr, B::Lt, B::LtEq, B::Gt, B::GtEq] {
            ops.push(SignedBinary {
                dst,
                a: 0,
                b: 1,
                op,
                width,
            });
            dst += 1;
        }
    }
    assert!(dst <= 96);
    let mut c = emit::HEADER.to_owned();
    let live = [u64::MAX; 99];
    emit::phase(&mut c, "syl_full", &ops, &live, &live);
    let cache = tempfile::tempdir().unwrap();
    fs::set_permissions(cache.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let values = [
        0,
        1,
        2,
        3,
        63,
        64,
        65,
        127,
        1 << 31,
        1 << 63,
        u64::MAX - 1,
        u64::MAX,
    ];
    for _ in 0..2 {
        let (library, _) = load(cache.path(), &c).unwrap();
        let phase = library.phase(c"syl_full").unwrap();
        for x in values {
            for y in values {
                let mut actual = [31; 99];
                actual[0] = x;
                actual[1] = y;
                let mut expected = actual;
                let failure = execute_scalar(&ops, &mut expected, false)
                    .map_or(u64::MAX, |(_, id)| id as u64);
                // SAFETY: the compiled operations use slots 0..99, and library remains live.
                assert_eq!(unsafe { phase(actual.as_mut_ptr()) }, failure);
                assert_eq!(actual, expected, "x={x} y={y}");
            }
        }
    }
    let entries = fs::read_dir(cache.path())
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(entries.len(), 1);
    let source = entries[0].path().join("model.c");
    fs::write(&source, "stale").unwrap();
    assert!(load(cache.path(), &c).is_err());
    fs::write(&source, &c).unwrap();
    fs::write(entries[0].path().join("sha256"), "invalid").unwrap();
    assert!(load(cache.path(), &c).is_err());
}

#[test]
fn known_in_bounds_sram_elides_check_and_late_loads_localize() {
    // slot 0: 4-bit address (mask 0xf -> max 15 < depth 16, NOT < depth 3)
    // slot 1: 1-bit enable
    // slot 2: data
    // slot 3: out_pow2, slot 4: out_nonpow2
    // slot 5..21: RAM pow2 (depth 16), slot 21..24: RAM nonpow2 (depth 3)
    let comb_ops = vec![
        Bits {
            dst: 0,
            source: 0,
            shift: 0,
            mask: 0xf,
            merge: false,
        },
        Gather {
            dst: 3,
            base: 5,
            depth: 16,
            address: 0,
        },
        Gather {
            dst: 4,
            base: 21,
            depth: 3,
            address: 0,
        },
    ];
    let mut c = emit::HEADER.to_owned();
    let mut inputs = [0u64; 24];
    inputs[0] = u64::MAX;
    inputs[2] = u64::MAX; // unused live-in must NOT be emitted in late-load mode
    let mut outputs = [0u64; 24];
    outputs[3] = u64::MAX;
    outputs[4] = u64::MAX;
    emit::phase(&mut c, "syl_full", &comb_ops, &inputs, &outputs);
    assert!(
        c.contains("p[5+v25]"),
        "expected unchecked pow2 gather:\n{c}"
    );
    assert!(
        c.contains("v25<3 ? p[21+v25] : 0"),
        "expected bounds-checked non-pow2 gather:\n{c}"
    );
    assert!(
        !c.contains("p[2]"),
        "unused live-in should not be loaded in Scatter-free phase:\n{c}"
    );

    // Scatter phase keeps upfront loads and elides bounds check only when known in bounds.
    let edge_ops = vec![
        Bits {
            dst: 0,
            source: 0,
            shift: 0,
            mask: 0xf,
            merge: false,
        },
        Scatter {
            base: 5,
            depth: 16,
            address: 0,
            data: 2,
            enable: 1,
        },
        Scatter {
            base: 21,
            depth: 3,
            address: 0,
            data: 2,
            enable: 1,
        },
    ];
    let mut edge_c = emit::HEADER.to_owned();
    let mut edge_in = [0u64; 24];
    edge_in[0] = u64::MAX;
    edge_in[1] = u64::MAX;
    edge_in[2] = u64::MAX;
    emit::phase(&mut edge_c, "syl_edge", &edge_ops, &edge_in, &[0u64; 24]);
    assert!(
        edge_c.contains("if (v2) p[5+v25]=v3;"),
        "expected unchecked pow2 scatter:\n{edge_c}"
    );
    assert!(
        edge_c.contains("if (v2 && v25<3) p[21+v25]=v3;"),
        "expected checked non-pow2 scatter:\n{edge_c}"
    );
}

#[test]
fn target_fingerprint_is_deterministic_for_selected_compiler() {
    let cc = super::compiler();
    let version = super::output(std::process::Command::new(cc).arg("--version")).unwrap();
    let fp1 = super::target_fingerprint(cc, &version).unwrap();
    let fp2 = super::target_fingerprint(cc, &version).unwrap();
    assert_eq!(fp1, fp2);
    assert!(!fp1.is_empty());
    if version.contains("clang") {
        assert!(fp1.contains("-target-cpu"));
        assert!(!fp1.contains("/tmp/"));
    }
}
