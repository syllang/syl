use super::*;

#[test]
fn active_low_reset_guards_share_only_the_same_source_version() {
    let mut ops = Vec::new();
    let mut outputs = vec![0; 16];
    for (n, rst) in [0, 0, 1, 0].into_iter().enumerate() {
        if n == 3 {
            ops.push(Op::Copy(0, 1));
        }
        ops.extend([
            Op::Binary {
                op: B::Div,
                a: 2,
                b: 3,
                dst: 4,
                mask: u64::MAX,
            },
            Op::Bits {
                source: rst,
                dst: 5,
                shift: 0,
                mask: 1,
                merge: false,
            },
            Op::Binary {
                op: B::Eq,
                a: 5,
                b: 6,
                dst: 7,
                mask: 1,
            },
            Op::Bits {
                source: 7,
                dst: 8,
                shift: 0,
                mask: 1,
                merge: false,
            },
            Op::Mux {
                cond: 8,
                a: 6,
                b: 4,
                dst: 9 + n,
            },
        ]);
        outputs[9 + n] = u64::MAX;
    }
    let groups = plan(&ops, &outputs).groups(&ops);
    assert_eq!(groups[0], [0, 5]);
    assert_eq!(groups[10], [10]);
    assert_eq!(groups[16], [16]);
}

#[test]
fn excessive_fanout_and_memory_addresses_remain_unconditional() {
    let mut ops = vec![Op::Binary {
        op: B::Mul,
        a: 0,
        b: 1,
        dst: 2,
        mask: u64::MAX,
    }];
    let mut outputs = vec![0; 32];
    for n in 0..9 {
        ops.push(Op::Mux {
            cond: 3 + n,
            a: 2,
            b: 0,
            dst: 12 + n,
        });
        outputs[12 + n] = 1;
    }
    assert!(matches!(plan(&ops, &outputs).demand[0], Demand::Always));
    ops.truncate(2);
    ops.push(Op::Gather {
        address: 2,
        dst: 21,
        base: 22,
        depth: 2,
    });
    assert!(matches!(plan(&ops, &outputs).demand[0], Demand::Always));
}
