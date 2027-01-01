use super::*;
use crate::{HwBinaryOp as B, fast_cpu::kernel};

fn config(bits: bool) -> Config {
    Config {
        target: 1,
        always_below: 0,
        bits,
        profile: true,
    }
}

// Private oracle harness. The final two extra words count group activations
// and producers whose observed output changes activated a successor.
fn native(
    ops: &[Op],
    live: &[u64],
    config: Config,
    test: impl FnOnce(&mut dyn FnMut(&mut [u64]) -> [u64; 2]),
) {
    let mut module = JITModule::new(JITBuilder::new(default_libcall_names()).unwrap());
    assert_eq!(module.target_config().pointer_type(), I64);
    let options = JitStepOptions {
        sparse: true,
        bits: config.bits,
        ..Default::default()
    };
    let (id, extra) = emit(&mut module, &mut 0, ops, live, options, config).unwrap();
    module.finalize_definitions().unwrap();
    type Run = unsafe extern "C" fn(*mut u64) -> u64;
    // SAFETY: emit uses the host ABI with one plane pointer and a u64 return.
    let run = unsafe { std::mem::transmute::<*const u8, Run>(module.get_finalized_function(id)) };
    let mut plane = vec![0; live.len() + extra];
    let counters = plane.len() - 2;
    test(&mut |visible| {
        plane[..live.len()].copy_from_slice(visible);
        plane[counters..].fill(0);
        // SAFETY: all fixtures below fit the visible plane including RAM.
        // The extra words are exactly those returned by emit with profiling.
        assert_eq!(unsafe { run(plane.as_mut_ptr()) }, u64::MAX);
        visible.copy_from_slice(&plane[..live.len()]);
        [plane[counters], plane[counters + 1]]
    });
    // SAFETY: the native entry point no longer has any users.
    unsafe { module.free_memory() }
}

#[test]
fn first_zero_then_pmp_byte_and_unobserved_high_bits() {
    let ops = [
        Op::Bits {
            dst: 1,
            source: 0,
            mask: 0xff,
            shift: -16,
            merge: false,
        },
        Op::Const(2, 1),
        Op::Binary {
            dst: 3,
            a: 1,
            b: 2,
            op: B::Add,
            mask: 255,
        },
    ];
    for bits in [false, true] {
        native(&ops, &[0, 0, 0, 255], config(bits), |settle| {
            let mut plane = [0; 4];
            assert_eq!(settle(&mut plane), [3, 1]);
            assert_eq!(plane[3], 1);
            plane[0] = 1 << 63;
            assert_eq!(settle(&mut plane), [u64::from(!bits), 0]);
            assert_eq!(settle(&mut plane), [0, 0]);
            plane[0] |= 0x55 << 16;
            assert_eq!(settle(&mut plane), [2, 1]);
            assert_eq!(plane[3], 0x56);
        });
    }
}

#[test]
fn cross_word_activation_carry_and_recycled_temporaries() {
    let mut ops = vec![Op::Const(2, 1)];
    for _ in 0..130 {
        ops.push(Op::Binary {
            dst: 3,
            a: if ops.len() == 1 { 0 } else { 3 },
            b: 2,
            op: B::Add,
            mask: !0,
        });
    }
    ops.extend([
        Op::Bits {
            dst: 4,
            source: 3,
            mask: 1,
            shift: -63,
            merge: false,
        },
        Op::Copy(3, 1),
        Op::Bits {
            dst: 4,
            source: 3,
            mask: 0xff00,
            shift: 8,
            merge: true,
        },
    ]);
    native(&ops, &[0, 0, 0, 0, 0xff01], config(true), |settle| {
        let mut plane = [0; 5];
        for (a, b) in [
            (0, 5),
            ((1 << 63) - 131, 5),
            ((1 << 63) - 130, 5),
            (0, 8),
            (u64::MAX, 0),
        ] {
            plane[0] = a;
            plane[1] = b;
            settle(&mut plane);
            assert_eq!(plane[4], (a.wrapping_add(130) >> 63) | (b << 8));
            assert_eq!(settle(&mut plane), [0, 0]);
        }
    });
}

#[test]
fn dynamic_ram_rereads_even_when_address_is_unchanged() {
    let ops = [
        Op::Gather {
            dst: 1,
            base: 3,
            depth: 2,
            address: 0,
        },
        Op::Copy(2, 1),
    ];
    let mut cfg = config(true);
    for threshold in [0, 2] {
        cfg.always_below = threshold;
        native(&ops, &[0, 0, !0, 0, 0], cfg, |settle| {
            let mut plane = [0; 5];
            for (addr, data) in [(0, 12), (0, 13), (1, 14), (1, 14), (7, 15), (0, 17)] {
                plane[0] = addr;
                plane[3] = data;
                plane[4] = !data;
                let mut expected = plane;
                kernel::execute(&ops, &mut expected, &mut [0], false);
                settle(&mut plane);
                assert_eq!(plane[2], expected[2]);
                assert_eq!(settle(&mut plane)[0], if threshold == 0 { 1 } else { 2 });
            }
        });
    }
}

#[test]
fn constant_and_or_masks_do_not_hide_observed_changes() {
    let ops = [
        Op::Const(1, 0xff),
        Op::Binary {
            dst: 2,
            a: 0,
            b: 1,
            op: B::BitAnd,
            mask: !0,
        },
        Op::Const(3, 0x0f),
        Op::Binary {
            dst: 4,
            a: 3,
            b: 2,
            op: B::BitOr,
            mask: !0,
        },
    ];
    native(&ops, &[0, 0, 0, 0, !0], config(true), |settle| {
        let mut plane = [0; 5];
        settle(&mut plane);
        assert_eq!(plane[4], 15);
        plane[0] = 0xff0f;
        assert_eq!(settle(&mut plane), [0, 0]);
        plane[0] |= 0x80;
        assert_eq!(settle(&mut plane), [2, 1]);
        assert_eq!(plane[4], 0x8f);
    });
}

#[test]
fn request_closure_includes_gather_and_preserves_deferred_fanout() {
    // One operation per group, all in a single bitmap word. The address
    // producer has no dynamic users, yet is essential in the request pass.
    let ops = [
        Op::Copy(1, 0),
        Op::Gather {
            dst: 2,
            base: 7,
            depth: 2,
            address: 1,
        },
        Op::Copy(3, 2),
        Op::Copy(4, 2),
        Op::Copy(5, 6),
    ];
    let live = [0, 0, 0, !0, !0, !0, 0, 0, 0];
    let mut req = [0; 9];
    req[3] = !0;
    let plan = plan::build(&ops, &live, config(true)).unwrap();
    let (request, full, end) = pending::schedules(&plan, &req, true).unwrap();
    assert_eq!(request.served, [0b111]);
    let mut module = JITModule::new(JITBuilder::new(default_libcall_names()).unwrap());
    assert_eq!(module.target_config().pointer_type(), I64);
    let options = JitStepOptions {
        sparse: true,
        bits: true,
        pending: true,
        count_pending: true,
        ..Default::default()
    };
    let [r, f] = [&request, &full].map(|s| {
        emit_phase(
            &mut module,
            &mut 0,
            &plan,
            live.len(),
            options,
            false,
            Some(s),
        )
        .unwrap()
    });
    module.finalize_definitions().unwrap();
    let mut plane = vec![0u64; end];
    type Run = unsafe extern "C" fn(*mut u64) -> u64;
    let settle = |id, plane: &mut [u64]| {
        assert_eq!(plane.len(), end);
        // SAFETY: both entries use the same checked plane, including RAM
        // words 7..9 and the complete instrumentation tail, with the host ABI.
        unsafe {
            let run = std::mem::transmute::<*const u8, Run>(module.get_finalized_function(id));
            assert_eq!(run(plane.as_mut_ptr()), u64::MAX);
        }
    };
    plane[7] = 10;
    plane[8] = 20;
    plane[6] = 9;
    settle(r, &mut plane);
    assert_eq!(&plane[3..6], &[10, 0, 0]);
    settle(f, &mut plane);
    assert_eq!(&plane[3..6], &[10, 10, 9]);
    assert_eq!(&plane[end - 6..], &[5, 3, 1, 3, 3, 1]);

    // Same-address write between edges and an independent non-request input.
    plane[7] = 11;
    plane[6] = 7;
    settle(r, &mut plane);
    settle(r, &mut plane);
    assert_eq!(&plane[3..6], &[11, 10, 9]);
    settle(f, &mut plane);
    assert_eq!(&plane[3..6], &[11, 11, 7]);

    // Response changes the address. A second request must see the new RAM
    // value, and restoring the original address must wake the first group.
    plane[0] = 1;
    settle(r, &mut plane);
    assert_eq!(plane[3], 20);
    plane[0] = 0;
    settle(f, &mut plane);
    assert_eq!(&plane[3..6], &[11, 11, 7]);
    plane[0] = 7;
    settle(r, &mut plane);
    assert_eq!(plane[3], 0);
    settle(f, &mut plane);
    assert_eq!(plane[4], 0);

    // Restart and enter through full settle with no preceding request.
    plane.fill(0);
    plane[7] = 33;
    settle(f, &mut plane);
    assert_eq!(&plane[3..6], &[33, 33, 0]);
    assert_eq!(&plane[end - 6..], &[5, 3, 1, 0, 5, 0]);
    // SAFETY: neither entry will be invoked again.
    unsafe { module.free_memory() }
}
