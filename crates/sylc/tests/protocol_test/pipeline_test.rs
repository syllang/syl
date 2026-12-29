use super::*;

#[test]
fn stage_options_conserve_transfers_across_cancel_stall_and_reset() {
    let p = Probe::new("pipeline_test.syl", "PipelineProbe");
    // Present a replacement while cancelling a resident word, then retry.
    let mut inputs = vec![
        (1, 17, 1, 0, 0),
        (1, 34, 1, 1, 0),
        (1, 34, 1, 0, 0),
        (0, 51, 1, 0, 0),
        (1, 68, 0, 1, 0),
        (1, 85, 1, 0, 0),
        (1, 102, 1, 1, 1),
    ];
    // Cover arbitrary upstream activity. Count only actual acceptances.
    let mut seed = 7u32;
    for i in 0..256 {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        let n = u64::from(seed);
        inputs.push(((n >> 24) & 1, i, (n >> 19) & 1, (n >> 13) & 1, 0));
    }
    let mut frames = inputs
        .iter()
        .map(|&(valid, data, ready, cancel, rst)| {
            vec![
                ("valid", valid),
                ("payload", data),
                ("ready", ready),
                ("cancel", cancel),
                ("rst", rst),
                ("drop", data & 1),
            ]
        })
        .collect::<Vec<_>>();
    for (name, hold, collapse) in [
        ("plain", false, false),
        ("holding", true, false),
        ("collapsing", false, true),
        ("both", true, true),
    ] {
        let mut queued = None;
        let mut idle_data = 0;
        let (mut accepted, mut delivered, mut killed, mut resets) = (0, 0, 0, 0);
        for (frame, &(valid, data, ready, cancel, rst)) in frames.iter_mut().zip(&inputs) {
            if rst == 1 {
                resets += usize::from(queued.take().is_some());
                idle_data = 0;
                continue;
            }
            let full = queued.is_some();
            let ack = if full {
                ready == 1 && cancel == 0
            } else {
                ready == 1 || collapse
            };
            let discard = !full && cancel == 1;
            let sample = (u64::from(ack) << 10)
                | (u64::from(discard) << 9)
                | (u64::from(full) << 8)
                | queued.unwrap_or(idle_data);
            frame.push((name, sample));
            if full && (ready == 1 || cancel == 1) {
                queued = None;
                if cancel == 1 {
                    killed += 1;
                } else {
                    delivered += 1;
                }
            }
            if ack && (valid == 1 || !hold) {
                idle_data = data;
            }
            if ack && valid == 1 && !discard {
                assert!(queued.replace(data).is_none());
                accepted += 1;
            }
            assert_eq!(
                accepted,
                delivered + killed + resets + usize::from(queued.is_some())
            );
        }
        assert!(killed > 0 && delivered > 0 && resets > 0, "{name}");
    }
    p.check(&frames.iter().map(Vec::as_slice).collect::<Vec<_>>(), None);

    let fill: Edge<'_> = &[("valid", 1), ("payload", 17), ("ready", 1)];
    p.check(
        &[
            fill,
            &[("valid", 1), ("cancel", 1), ("ready", 1), ("fault", 1)],
        ],
        Some("Stage advertised ready during occupied cancellation"),
    );
    for (fault, diagnostic) in [
        (1, "Stage ready disagrees"),
        (2, "Stage cancellation propagated incorrectly"),
        (3, "Stage lost or duplicated a word"),
        (4, "Stage output payload mismatch (expected 0x11, got 0x00)"),
    ] {
        p.check(&[fill, &[("fault", fault)]], Some(diagnostic));
    }
    p.check(
        &[&[("valid", 1), ("drop", 1), ("leak", 1)]],
        Some("Drop link valid mismatch"),
    );

    p.check(
        &[&[("valid", 1), ("payload", 255), ("fault", 5)]],
        Some("Drop link payload mismatch (expected 0xff, got 0x00)"),
    );

    let offered: Edge<'_> = &[("stage_valid", 1), ("stage_payload", 7)];
    p.check(
        &[
            offered,
            &[
                ("stage_valid", 1),
                ("stage_payload", 7),
                ("stage_cancel", 1),
            ],
            &[],
        ],
        None,
    );
    p.check(&[offered, &[("flush", 1)], &[]], None);
    p.check(&[offered, &[]], Some("Stage valid dropped"));
    p.check(
        &[offered, &[("stage_valid", 1), ("stage_cancel", 1)]],
        Some("Stage payload changed during stall (0x07 -> 0x00)"),
    );
    p.check(
        &[&[("stage_valid", 1), ("flush", 1)]],
        Some("Stage offered a word during flush"),
    );
}

#[test]
fn pipelined_alu_flush_preserves_the_command_waiting_behind_it() {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/pipeline_user.syl");
    let p = Probe::from_source(source, "PipelinedAlu", &[("W", 8)]);
    // AluCmd packs op, a, b and last, most significant field first.
    let add = (9 << 9) | (3 << 1) | 1;
    let xor = (1 << 17) | (0x5a << 9) | (0xa5 << 1);
    p.check(
        &[
            &[
                ("cmd_in_valid", 1),
                ("cmd_in_payload", add),
                ("cmd_in_ready", 1),
            ],
            // Drop the first response while another command waits at the input.
            &[
                ("cmd_in_valid", 1),
                ("cmd_in_payload", xor),
                ("flush_response", 1),
                ("rsp_out_ready", 1),
                ("cmd_in_ready", 0),
                ("rsp_out_valid", 0),
            ],
            &[
                ("cmd_in_valid", 1),
                ("cmd_in_payload", xor),
                ("cmd_in_ready", 1),
                ("rsp_out_valid", 0),
            ],
            &[("rsp_out_valid", 1), ("rsp_out_payload", 0xff << 1)],
            &[
                ("cmd_in_valid", 1),
                ("cmd_in_payload", add),
                ("stall_decode", 1),
                ("cmd_in_ready", 0),
                ("rsp_out_ready", 1),
                ("rsp_out_valid", 1),
                ("rsp_out_payload", 0xff << 1),
            ],
            &[
                ("cmd_in_valid", 1),
                ("cmd_in_payload", add),
                ("cmd_in_ready", 1),
                ("rsp_out_valid", 0),
            ],
            &[
                ("rsp_out_ready", 1),
                ("rsp_out_valid", 1),
                ("rsp_out_payload", (12 << 1) | 1),
            ],
            &[("rsp_out_valid", 0)],
        ],
        None,
    );
}
