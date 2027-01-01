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
