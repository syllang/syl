use super::{
    kernel::{FastOp as Op, execute_scalar},
    opt::{MemLimb, optimize},
};
use crate::HwBinaryOp as B;

#[test]
fn constant_folding_and_signed_edge_cases_match_scalar() {
    let mut comb = vec![
        Op::Const(1, i64::MIN as u64),
        Op::Const(2, u64::MAX),
        Op::Const(3, 0),
        Op::Const(4, 64),
        Op::Const(5, 8),
        Op::SignedBinary {
            dst: 6,
            a: 1,
            b: 2,
            op: B::Div,
            width: 64,
        },
        Op::SignedBinary {
            dst: 7,
            a: 1,
            b: 2,
            op: B::Rem,
            width: 64,
        },
        Op::SignedBinary {
            dst: 8,
            a: 4,
            b: 5,
            op: B::Div,
            width: 64,
        },
        Op::Binary {
            dst: 9,
            a: 4,
            b: 3,
            op: B::Div,
            mask: u64::MAX,
        },
        Op::Binary {
            dst: 10,
            a: 5,
            b: 4,
            op: B::Shl,
            mask: u64::MAX,
        },
        Op::Binary {
            dst: 11,
            a: 4,
            b: 5,
            op: B::Mul,
            mask: u64::MAX,
        },
    ];
    let original = comb.clone();
    let mut edge = Vec::new();
    let signals: Vec<(usize, u32)> = (0..12).map(|s| (s, 64)).collect();
    optimize(&mut comb, &mut edge, &signals, &[], 12, 13, 16);

    // Every folded output slot should be a constant with exact scalar semantics.
    assert!(
        comb.iter().all(|op| matches!(op, Op::Const(..))),
        "expected all ops folded to Const, got: {comb:?}"
    );
    let mut expected = [0u64; 16];
    let mut actual = [0u64; 16];
    execute_scalar(&original, &mut expected, false);
    execute_scalar(&comb, &mut actual, false);
    assert_eq!(actual[..12], expected[..12]);
    assert_eq!(actual[6], i64::MIN as u64);
    assert_eq!(actual[7], 0);
    assert_eq!(actual[8], 8);
    assert_eq!(actual[9], 0);
    assert_eq!(actual[10], 0);
    assert_eq!(actual[11], 512);
}

#[test]
fn known_bits_simplifies_masks_merges_identities_and_muxes() {
    // slot 0: 4-bit signal (high bits known 0)
    // slot 1: 1-bit signal (high bits known 0)
    // slot 2..6: 64-bit signals
    // slot 7: zero_slot
    // slots 8..16: temps (>= fixed=8)
    let mut comb = vec![
        // Redundant mask on 4-bit signal -> Copy
        Op::Bits {
            dst: 8,
            source: 0,
            shift: 0,
            mask: 0xf,
            merge: false,
        },
        // Add with zero_slot -> Copy
        Op::Binary {
            dst: 9,
            a: 8,
            b: 7,
            op: B::Add,
            mask: 0xf,
        },
        // Merge into dst whose retained bits are already known 0 -> merge=false -> Copy
        Op::Const(10, 0),
        Op::Bits {
            dst: 10,
            source: 9,
            shift: 0,
            mask: 0xf,
            merge: true,
        },
        Op::Copy(2, 10),
        // Mux with known-zero condition -> selects b (slot 0)
        Op::Mux {
            dst: 3,
            cond: 7,
            a: 1,
            b: 0,
        },
        // AndAnd with const 1 and 1-bit signal -> Copy
        Op::Const(11, 1),
        Op::Binary {
            dst: 4,
            a: 11,
            b: 1,
            op: B::AndAnd,
            mask: 1,
        },
        // Mul by 0 -> Const 0
        Op::Binary {
            dst: 5,
            a: 0,
            b: 7,
            op: B::Mul,
            mask: u64::MAX,
        },
        // BitAnd with constant mask 0xff00 on 4-bit signal -> Const 0
        Op::Const(12, 0xff00),
        Op::Binary {
            dst: 6,
            a: 0,
            b: 12,
            op: B::BitAnd,
            mask: u64::MAX,
        },
    ];
    let original = comb.clone();
    let mut edge = Vec::new();
    let signals = vec![(0, 4), (1, 1), (2, 64), (3, 64), (4, 64), (5, 64), (6, 64)];
    optimize(&mut comb, &mut edge, &signals, &[], 7, 8, 16);

    assert!(
        !comb
            .iter()
            .any(|op| matches!(op, Op::Bits { .. } | Op::Binary { .. } | Op::Mux { .. })),
        "expected all redundant Bits/Binary/Mux simplified away, got: {comb:?}"
    );
    for x in 0..16u64 {
        for y in 0..2u64 {
            let mut expected = [0u64; 16];
            expected[0] = x;
            expected[1] = y;
            let mut actual = expected;
            execute_scalar(&original, &mut expected, false);
            execute_scalar(&comb, &mut actual, false);
            assert_eq!(actual[..7], expected[..7], "x={x} y={y}");
        }
    }
}

#[test]
fn dead_unwritten_memory_pruning_preserves_initialized_and_written_rams() {
    // Signals: 0 (addr, 4b), 1 (en, 1b), 2 (out_dead, 64b), 3 (out_init, 64b), 4 (out_written, 64b), 5 (disabled_en, 1b)
    // RAM A (dead, unwritten, zero init): slots 6..10 (depth 4)
    // RAM B (unwritten, nonzero init): slots 10..14 (depth 4)
    // RAM C (written in edge): slots 14..18 (depth 4)
    // zero_slot: 18, fixed: 19, slots: 24
    let mut comb = vec![
        Op::Const(5, 0),
        Op::Gather {
            dst: 19,
            base: 6,
            depth: 4,
            address: 0,
        },
        Op::Binary {
            dst: 2,
            a: 19,
            b: 0,
            op: B::Mul,
            mask: u64::MAX,
        },
        Op::Gather {
            dst: 3,
            base: 10,
            depth: 4,
            address: 0,
        },
        Op::Gather {
            dst: 4,
            base: 14,
            depth: 4,
            address: 0,
        },
    ];
    let mut edge = vec![
        // Statically disabled scatter to RAM A -> dropped -> RAM A becomes unwritten!
        Op::Scatter {
            base: 6,
            depth: 4,
            address: 0,
            data: 0,
            enable: 5,
        },
        // Live scatter to RAM C -> kept!
        Op::Scatter {
            base: 14,
            depth: 4,
            address: 0,
            data: 0,
            enable: 1,
        },
    ];
    let signals = vec![(0, 4), (1, 1), (2, 64), (3, 64), (4, 64), (5, 1)];
    let mem_limbs = vec![
        MemLimb {
            base: 6,
            valid_mask: u64::MAX,
            has_nonzero_init: false,
        },
        MemLimb {
            base: 10,
            valid_mask: u64::MAX,
            has_nonzero_init: true,
        },
        MemLimb {
            base: 14,
            valid_mask: u64::MAX,
            has_nonzero_init: false,
        },
    ];
    optimize(&mut comb, &mut edge, &signals, &mem_limbs, 18, 19, 24);

    // RAM A scatter and gather must both be eliminated, cascading Mul to Const(2, 0).
    assert!(
        !edge
            .iter()
            .any(|op| matches!(op, Op::Scatter { base: 6, .. }))
    );
    assert!(
        !comb
            .iter()
            .any(|op| matches!(op, Op::Gather { base: 6, .. }))
    );
    assert!(comb.contains(&Op::Const(2, 0)));
    // RAM B (nonzero init) and RAM C (live scatter) must remain untouched.
    assert!(
        comb.iter()
            .any(|op| matches!(op, Op::Gather { base: 10, .. }))
    );
    assert!(
        comb.iter()
            .any(|op| matches!(op, Op::Gather { base: 14, .. }))
    );
    assert!(
        edge.iter()
            .any(|op| matches!(op, Op::Scatter { base: 14, .. }))
    );
}

#[test]
fn clobber_safe_cse_handles_reused_temporaries_and_preserves_semantics() {
    // Fixed signals: 0, 1 (inputs), 2, 3, 4 (outputs); zero_slot: 5; fixed: 6; temps: 6, 7
    let mut comb = vec![
        // Compute a + b into temp 6, save into signal 2
        Op::Binary {
            dst: 6,
            a: 0,
            b: 1,
            op: B::Add,
            mask: u64::MAX,
        },
        Op::Copy(2, 6),
        // Overwrite temp 6 with something else
        Op::Binary {
            dst: 6,
            a: 0,
            b: 1,
            op: B::BitXor,
            mask: u64::MAX,
        },
        Op::Copy(3, 6),
        // Recompute b + a (commutative duplicate of a + b!) into temp 7 -> should reuse signal 2, NOT clobbered temp 6!
        Op::Binary {
            dst: 7,
            a: 1,
            b: 0,
            op: B::Add,
            mask: u64::MAX,
        },
        Op::Copy(4, 7),
    ];
    let original = comb.clone();
    let mut edge = Vec::new();
    let signals: Vec<(usize, u32)> = (0..5).map(|s| (s, 64)).collect();
    optimize(&mut comb, &mut edge, &signals, &[], 5, 6, 8);

    // Only one Add should remain!
    let add_count = comb
        .iter()
        .filter(|op| matches!(op, Op::Binary { op: B::Add, .. }))
        .count();
    assert_eq!(add_count, 1, "expected commutative Add CSE, got: {comb:?}");
    for x in [0u64, 1, 17, u64::MAX] {
        for y in [0u64, 3, 42, u64::MAX - 5] {
            let mut expected = [0u64; 8];
            expected[0] = x;
            expected[1] = y;
            let mut actual = expected;
            execute_scalar(&original, &mut expected, false);
            execute_scalar(&comb, &mut actual, false);
            assert_eq!(actual[..5], expected[..5], "x={x} y={y}");
        }
    }
}
