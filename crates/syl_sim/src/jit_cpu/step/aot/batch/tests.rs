use super::*;
use crate::HwBinaryOp as B;

fn test_binding() -> ValidatedBinding {
    ValidatedBinding {
        clk: 0,
        rst: 1,
        boot: 2,
        ticks: 3,
        irq: 4,
        mem_ready: 5,
        mem_retry: 6,
        mem_rdata: 7,
        mem_error: 8,
        mem_valid: 9,
        mem_store: 10,
        mem_addr: 11,
        mem_size: 12,
        mem_wdata: 13,
        retire: 14,
        pc: 15,
        insn: 16,
        rd: 17,
        data: 18,
        mode: 19,
        trap: 20,
        dram_base: 0x8000_0000,
        dram_len: 4096,
        reset_cycles: 4,
        ticks_div: 10,
        timer_irq_mask: 128,
    }
}

fn call_plan(
    b: &ValidatedBinding,
    n_slots: usize,
    full_ops: &[Op],
    full_inputs: &[u64],
    full_outputs: &[u64],
    edge_ops: &[Op],
    edge_inputs: &[u64],
    state: &[u64],
) -> Result<String, RuntimeError> {
    let slot_masks = vec![u64::MAX; n_slots];
    let mut c = String::new();
    #[cfg(any(feature = "aot-cone", feature = "aot-prefix"))]
    let mut full_c = String::new();
    #[cfg(any(feature = "aot-cone", feature = "aot-prefix"))]
    let (_, full_plan) = emit::phase_with_masks_and_plan(
        &mut full_c,
        "syl_full",
        full_ops,
        full_inputs,
        full_outputs,
        &slot_masks,
    );
    #[cfg(any(feature = "aot-cone", feature = "aot-prefix"))]
    c.push_str(&full_c);
    plan_and_emit(
        &mut c,
        b,
        n_slots,
        full_ops,
        full_inputs,
        full_outputs,
        edge_ops,
        edge_inputs,
        state,
        &slot_masks,
        #[cfg(any(feature = "aot-cone", feature = "aot-prefix"))]
        full_plan.as_ref(),
    )?;
    Ok(c)
}

#[test]
fn accepts_disjoint_cut_and_partitions_early_response_op() {
    let b = test_binding();
    // Slots: 0..=20 ports, 21 = reg_pc, 22 = tmp_resp, 23 = reg_data
    let n_slots = 24;
    // Put a response-dependent op BEFORE the request op to verify stable partitioning.
    let full_ops = vec![
        Op::Binary {
            dst: 22,
            a: b.mem_rdata,
            b: b.ticks,
            op: B::Add,
            mask: u64::MAX,
        },
        Op::Const(b.mem_valid, 1),
        Op::Const(b.mem_store, 0),
        Op::Copy(b.mem_addr, 21),
        Op::Const(b.mem_size, 2),
        Op::Const(b.mem_wdata, 0),
        Op::Const(b.retire, 1),
        Op::Copy(b.pc, 21),
        Op::Copy(b.insn, 22),
        Op::Const(b.rd, 1),
        Op::Copy(b.data, 22),
        Op::Const(b.mode, 3),
        Op::Copy(b.trap, b.mem_error),
    ];
    let mut full_inputs = vec![0u64; n_slots];
    full_inputs[b.mem_rdata] = u64::MAX;
    full_inputs[b.mem_error] = 1;
    full_inputs[b.ticks] = u64::MAX;
    full_inputs[21] = u64::MAX;
    let mut full_outputs = vec![0u64; n_slots];
    for s in 9..=20 {
        full_outputs[s] = u64::MAX;
    }
    full_outputs[22] = u64::MAX;

    let edge_ops = vec![Op::Copy(23, 22)];
    let mut edge_inputs = vec![0u64; n_slots];
    edge_inputs[22] = u64::MAX;
    let mut state = vec![0u64; n_slots];
    state[23] = u64::MAX;

    let c = call_plan(
        &b,
        n_slots,
        &full_ops,
        &full_inputs,
        &full_outputs,
        &edge_ops,
        &edge_inputs,
        &state,
    )
    .expect("disjoint cut should be accepted");
    assert!(c.contains("syl_run_v1"));
    assert!(c.contains("syl_run_trace"));
    assert!(c.contains("syl_ram_get"));
    let run_section = &c[c.find("syl_run_core").unwrap()..];
    // Response-dependent op must appear strictly AFTER the DRAM probe.
    let probe_pos = run_section.find("const U response=").unwrap();
    let resp_use = run_section.find("const U v25=(v8 + v4)").unwrap();
    assert!(resp_use > probe_pos, "response op was not partitioned after probe");
}

#[test]
fn rejects_response_feeding_request_directly_and_indirectly() {
    let b = test_binding();
    let n_slots = 32;
    let mut full_inputs = vec![0u64; n_slots];
    full_inputs[b.mem_rdata] = u64::MAX;
    full_inputs[b.mem_error] = 1;
    full_inputs[21] = u64::MAX;
    let mut full_outputs = vec![0u64; n_slots];
    for s in 9..=20 {
        full_outputs[s] = u64::MAX;
    }
    let state = vec![0u64; n_slots];
    let edge_inputs = vec![0u64; n_slots];

    // 1) Direct: mem_addr depends on mem_rdata
    let direct_ops = vec![
        Op::Copy(b.mem_addr, b.mem_rdata),
        Op::Const(b.mem_valid, 1),
    ];
    assert!(
        call_plan(
            &b,
            n_slots,
            &direct_ops,
            &full_inputs,
            &full_outputs,
            &[],
            &edge_inputs,
            &state
        )
        .is_err()
    );

    // 2) Indirect via Bits { merge: true } old-dst carrying mem_error into mem_wdata
    let merge_ops = vec![
        Op::Copy(22, b.mem_error),
        Op::Bits {
            dst: 22,
            source: 21,
            shift: 1,
            mask: !1u64,
            merge: true,
        },
        Op::Copy(b.mem_wdata, 22),
    ];
    assert!(
        call_plan(
            &b,
            n_slots,
            &merge_ops,
            &full_inputs,
            &full_outputs,
            &[],
            &edge_inputs,
            &state
        )
        .is_err()
    );

    // 3) Indirect via Gather address depending on mem_rdata feeding mem_valid
    let gather_ops = vec![
        Op::Bits {
            dst: 22,
            source: b.mem_rdata,
            shift: 0,
            mask: 3,
            merge: false,
        },
        Op::Gather {
            dst: b.mem_valid,
            base: 24,
            depth: 4,
            address: 22,
        },
    ];
    assert!(
        call_plan(
            &b,
            n_slots,
            &gather_ops,
            &full_inputs,
            &full_outputs,
            &[],
            &edge_inputs,
            &state
        )
        .is_err()
    );
}

#[test]
fn rejects_clock_in_edge_side_effect_in_low_and_slot_aliases() {
    let b = test_binding();
    let n_slots = 24;
    let full_inputs = vec![0u64; n_slots];
    let mut full_outputs = vec![0u64; n_slots];
    for s in 9..=20 {
        full_outputs[s] = u64::MAX;
    }
    let state = vec![0u64; n_slots];

    // Edge reads clock directly
    let mut bad_edge_in = vec![0u64; n_slots];
    bad_edge_in[b.clk] = 1;
    assert!(
        call_plan(
            &b,
            n_slots,
            &[Op::Const(b.mem_valid, 0)],
            &full_inputs,
            &full_outputs,
            &[],
            &bad_edge_in,
            &state
        )
        .is_err()
    );

    // Low phase has Check (side effect)
    assert!(
        call_plan(
            &b,
            n_slots,
            &[Op::Check(b.rst, 0)],
            &full_inputs,
            &full_outputs,
            &[],
            &vec![0u64; n_slots],
            &state
        )
        .is_err()
    );

    // Low-published slot aliases edge state
    let mut bad_state = vec![0u64; n_slots];
    bad_state[21] = u64::MAX;
    let mut out_alias = full_outputs.clone();
    out_alias[21] = u64::MAX;
    assert!(
        call_plan(
            &b,
            n_slots,
            &[Op::Const(21, 5)],
            &full_inputs,
            &out_alias,
            &[],
            &vec![0u64; n_slots],
            &bad_state
        )
        .is_err()
    );
}

#[cfg(feature = "aot-prefix")]
#[test]
fn direct_memo_for_pure_state_and_staged_memo_for_driven_input() {
    let b = test_binding();
    // Build a circuit with TWO heavy cones (>200 work each so both outline):
    // Cone A keyed solely on register slot 21 -> Direct (calls syl_full_memo_0(p), no pending_0)
    // Cone B keyed on driven input `ticks` (slot 3) -> Staged (uses pending_1 / view_1 / syl_copy_words)
    let n_slots = 26;
    let mut full_ops = Vec::new();
    full_ops.push(Op::Const(24, 7));
    full_ops.push(Op::Binary {
        dst: 22,
        a: 21,
        b: 24,
        op: B::Add,
        mask: u64::MAX,
    });
    for i in 0..220u64 {
        full_ops.push(Op::Const(24, i * 13 + 3));
        full_ops.push(Op::Binary {
            dst: 22,
            a: 22,
            b: 24,
            op: B::BitXor,
            mask: u64::MAX,
        });
    }
    full_ops.push(Op::Const(25, 11));
    full_ops.push(Op::Binary {
        dst: 23,
        a: b.ticks,
        b: 25,
        op: B::Add,
        mask: u64::MAX,
    });
    for i in 0..220u64 {
        full_ops.push(Op::Const(25, i * 17 + 5));
        full_ops.push(Op::Binary {
            dst: 23,
            a: 23,
            b: 25,
            op: B::BitXor,
            mask: u64::MAX,
        });
    }
    full_ops.push(Op::Const(b.mem_valid, 0));
    full_ops.push(Op::Binary {
        dst: b.data,
        a: 22,
        b: 23,
        op: B::BitXor,
        mask: u64::MAX,
    });

    let mut full_inputs = vec![0u64; n_slots];
    full_inputs[21] = u64::MAX;
    full_inputs[b.ticks] = u64::MAX;
    let mut full_outputs = vec![0u64; n_slots];
    for s in 9..=20 {
        full_outputs[s] = u64::MAX;
    }

    let c = call_plan(
        &b,
        n_slots,
        &full_ops,
        &full_inputs,
        &full_outputs,
        &[],
        &vec![0u64; n_slots],
        &vec![0u64; n_slots],
    )
    .expect("two-memo circuit should plan cleanly");

    let run_section = &c[c.find("syl_run_core").unwrap()..];
    // Pure state memo calls syl_full_memo_* directly with no pending buffer,
    // while driven-input memo uses staged syl_batch_memo_* + pending_* + syl_copy_words.
    assert!(
        run_section.contains("syl_full_memo_"),
        "expected direct pure-state memo call in syl_run_core"
    );
    assert!(
        run_section.contains("syl_batch_memo_"),
        "expected staged cold helper for driven-input memo"
    );
    assert!(
        run_section.contains("syl_copy_words("),
        "expected post-acceptance copy for staged memo"
    );
}

#[test]
fn valid_branch_and_tick_remainder_width_codegen() {
    let mut b = test_binding();
    let n_slots = 24;
    let full_ops = vec![
        Op::Const(b.mem_valid, 1),
        Op::Const(b.mem_store, 0),
        Op::Const(b.mem_addr, b.dram_base),
        Op::Const(b.mem_size, 3),
        Op::Const(b.mem_wdata, 0),
    ];
    let full_inputs = vec![0u64; n_slots];
    let mut full_outputs = vec![0u64; n_slots];
    for s in 9..=20 {
        full_outputs[s] = u64::MAX;
    }
    let c32 = call_plan(
        &b,
        n_slots,
        &full_ops,
        &full_inputs,
        &full_outputs,
        &[],
        &vec![0u64; n_slots],
        &vec![0u64; n_slots],
    )
    .unwrap();
    assert!(c32.contains(
        "if (valid && __builtin_expect(((addr & (n - 1)) || off > len - n), 0)) { rc=1; break; }"
    ));
    assert!(c32.contains("unsigned tick_r=(unsigned)(start%10ULL);"));
    assert!(c32.contains("if (++tick_r == 10U) { tick_r=0; ++tick_q; }"));
    assert!(c32.contains("__attribute__((visibility(\"default\"), aligned(64), section(\".text.hot\"))) uint32_t syl_run_v1("));
    assert!(c32.contains("static __attribute__((noinline, cold, section(\".text.cold\"))) uint32_t syl_run_trace("));

    // Huge ticks_div (> u32::MAX) must stay 64-bit exact.
    b.ticks_div = (u32::MAX as u64) + 5;
    let c64 = call_plan(
        &b,
        n_slots,
        &full_ops,
        &full_inputs,
        &full_outputs,
        &[],
        &vec![0u64; n_slots],
        &vec![0u64; n_slots],
    )
    .unwrap();
    assert!(c64.contains(&format!("U tick_r=start%{}ULL;", b.ticks_div)));
    assert!(c64.contains(&format!("if (++tick_r == {}ULL) {{ tick_r=0; ++tick_q; }}", b.ticks_div)));
}

#[path = "../../../../../examples/fixtures/compile_test.rs"]
mod compile_fixture;

#[test]
fn run_batch_v1_decodes_request_changed_after_committed_prefix() {
    use super::super::super::JitStepper;
    use std::{cell::Cell, fs, os::unix::fs::PermissionsExt};

    const DRAM_BASE: u64 = 0x8000_0000;
    const DRAM_LEN: usize = 4096;
    const BEFORE: [u64; 5] = [1, 1, DRAM_BASE + 16, 3, 102];
    const AFTER: [u64; 5] = [1, 0, DRAM_BASE + 24, 2, 0];

    let source = r#"
cell TinyRc2<D: Domain>(
    clk: in Clock<D>,
    rst: in Reset<D>,
    boot: in UInt<64>,
    ticks: in UInt<64>,
    irq: in UInt<12>,
    mem_ready: in Bit,
    mem_retry: in Bit,
    mem_rdata: in UInt<64>,
    mem_error: in Bit,
    mem_valid: out Bit,
    mem_store: out Bit,
    mem_addr: out UInt<64>,
    mem_size: out UInt<2>,
    mem_wdata: out UInt<64>,
    retire: out Bit,
    pc: out UInt<64>,
    insn: out UInt<32>,
    rd: out UInt<5>,
    data: out UInt<64>,
    mode: out UInt<2>,
    trap: out Bit
) {
    reg step: UInt<64> reset(rst, 0)
    next step := step + 1
    mem_valid := 1
    mem_store := 1
    mem_addr := boot + (step << 3)
    mem_size := 3
    mem_wdata := step + 100
    retire := 1
    pc := step
    insn := 1
    rd := 0
    data := step xor mem_rdata
    mode := 0
    trap := 0
}
"#;
    let ir = compile_fixture::compile(&[("tiny_rc2", source)]);
    let design = SimDesign::lower(&ir, "TinyRc2", &Default::default()).unwrap();
    let cache = tempfile::tempdir().unwrap();
    fs::set_permissions(cache.path(), fs::Permissions::from_mode(0o700)).unwrap();

    let probe = JitStepper::new(&design).unwrap();
    let binding = AotBatchBindingV1 {
        clk: probe.port("clk").unwrap(),
        rst: probe.port("rst").unwrap(),
        boot: probe.port("boot").unwrap(),
        ticks: probe.port("ticks").unwrap(),
        irq: probe.port("irq").unwrap(),
        mem_ready: probe.port("mem_ready").unwrap(),
        mem_retry: probe.port("mem_retry").unwrap(),
        mem_rdata: probe.port("mem_rdata").unwrap(),
        mem_error: probe.port("mem_error").unwrap(),
        mem_valid: probe.port("mem_valid").unwrap(),
        mem_store: probe.port("mem_store").unwrap(),
        mem_addr: probe.port("mem_addr").unwrap(),
        mem_size: probe.port("mem_size").unwrap(),
        mem_wdata: probe.port("mem_wdata").unwrap(),
        retire: probe.port("retire").unwrap(),
        pc: probe.port("pc").unwrap(),
        insn: probe.port("insn").unwrap(),
        rd: probe.port("rd").unwrap(),
        data: probe.port("data").unwrap(),
        mode: probe.port("mode").unwrap(),
        trap: probe.port("trap").unwrap(),
        dram_base: DRAM_BASE,
        dram_len: DRAM_LEN as u64,
        reset_cycles: 4,
        ticks_div: 10,
        timer_irq_mask: 128,
    };

    // SAFETY: private test-owned directory and trusted local compiler.
    let mut reference = unsafe { JitStepper::with_aot_batch(&design, cache.path(), binding) }.unwrap();
    // SAFETY: private test-owned directory and trusted local compiler.
    let mut actual = unsafe { JitStepper::with_aot_batch(&design, cache.path(), binding) }.unwrap();

    let init_and_reset = |s: &mut JitStepper| {
        s.drive(binding.boot, DRAM_BASE).unwrap();
        s.drive(binding.mem_ready, 1).unwrap();
        s.drive(binding.mem_retry, 0).unwrap();
        s.drive(binding.mem_rdata, 0).unwrap();
        s.drive(binding.mem_error, 0).unwrap();
        s.drive(binding.ticks, 0).unwrap();
        s.drive(binding.irq, 0).unwrap();
        s.drive(binding.rst, 1).unwrap();
        for _ in 0..4 {
            s.settle();
            s.commit().unwrap();
        }
        s.drive(binding.rst, 0).unwrap();
    };
    init_and_reset(&mut reference);
    init_and_reset(&mut actual);

    let mut ref_ram = vec![0u8; DRAM_LEN];
    let mut ref_totals = AotBatchTotalsV1::default();
    let ref_prog = reference
        .run_batch_v1(&mut ref_ram, &mut ref_totals, u64::MAX, 2, None)
        .unwrap();
    assert_eq!(ref_prog.done, 2);
    assert_eq!(ref_prog.exit, AotBatchExitV1::Budget);

    thread_local! {
        static REAL_BATCH: Cell<Option<BatchRunFn>> = const { Cell::new(None) };
    }

    unsafe extern "C" fn stub_rc2_after_prefix(
        plane: *mut u64,
        ram: *mut u8,
        len: u64,
        io: *mut u64,
        budget: u64,
        sink: Option<EventFn>,
        ctx: *mut c_void,
    ) -> u32 {
        assert_eq!(budget, 5);
        let real = REAL_BATCH.with(|c| c.get()).expect("real batch fn installed");
        // Commit a real prefix of 2 cycles, then simulate RequestChanged on cycle 3
        // with zero progress on the failing cycle.
        let rc = unsafe { real(plane, ram, len, io, 2, sink, ctx) };
        assert_eq!(rc, 0);
        unsafe {
            assert_eq!(*io.add(3), 2);
            for (i, &w) in BEFORE.iter().enumerate() {
                *io.add(27 + i) = w;
            }
            for (i, &w) in AFTER.iter().enumerate() {
                *io.add(32 + i) = w;
            }
        }
        2
    }

    REAL_BATCH.with(|c| c.set(actual.batch));
    actual.batch = Some(stub_rc2_after_prefix);

    let mut actual_ram = vec![0u8; DRAM_LEN];
    let mut actual_totals = AotBatchTotalsV1::default();
    let progress = actual
        .run_batch_v1(&mut actual_ram, &mut actual_totals, u64::MAX, 5, None)
        .unwrap();
    REAL_BATCH.with(|c| c.set(None));

    assert_eq!(progress.done, 2);
    assert_eq!(
        progress.exit,
        AotBatchExitV1::RequestChanged {
            before: BEFORE,
            after: AFTER,
        }
    );
    assert_eq!(actual.cycle(), 6);
    assert_eq!(actual.failure(), None);
    assert_eq!(actual.plane, reference.plane);
    assert_eq!(actual_ram, ref_ram);
    assert_eq!(actual_totals, ref_totals);
    assert_eq!(progress.last_ticks, ref_prog.last_ticks);
    assert_eq!(progress.last_irq, ref_prog.last_irq);
    assert_eq!(progress.last_rdata, ref_prog.last_rdata);
    assert_eq!(progress.last_error, ref_prog.last_error);
}
