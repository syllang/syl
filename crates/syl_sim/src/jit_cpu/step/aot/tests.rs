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
