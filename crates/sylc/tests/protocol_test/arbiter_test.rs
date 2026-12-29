use super::*;

#[test]
fn round_robin_grants_and_stream_transfers_survive_backpressure() {
    let p = Probe::new("arbiter_test.syl", "ArbiterProbe");
    let stall: Edge<'_> = &[("req", 4), ("winner", 4)];
    p.check(
        &[
            stall,
            &[("req", 5), ("winner", 4)],
            &[("req", 7), ("ready", 1), ("winner", 4)],
            &[("req", 3), ("ready", 1), ("winner", 1)],
            &[("req", 2), ("ready", 1), ("winner", 2)],
            &[("winner", 0)],
            stall,
            &[("rst", 1)],
            &[("winner", 0)],
        ],
        None,
    );

    for (grant, valid, diagnostic) in [
        (3, 1, "Arbiter granted multiple lanes"),
        (1, 0, "Arbiter grant_valid disagrees"),
        (4, 1, "Arbiter granted an inactive lane"),
        (0, 0, "Arbiter missed a request"),
    ] {
        p.check(
            &[&[
                ("req", 3),
                ("inject", 1),
                ("bad_grant", grant),
                ("bad_valid", valid),
            ]],
            Some(diagnostic),
        );
    }
    for ready in 0..=1 {
        p.check(
            &[
                stall,
                &[
                    ("req", 5),
                    ("ready", ready),
                    ("inject", 1),
                    ("bad_grant", 1),
                    ("bad_valid", 1),
                ],
            ],
            Some("Arbiter changed a stalled grant"),
        );
    }
    // The losing requester withdraws while its request is pending.
    p.check(
        &[&[("req", 3), ("ready", 1)], &[]],
        Some("Requester withdrew a pending request"),
    );

    let waiting: Edge<'_> = &[
        ("lanes_payload", 0x3210),
        ("lanes_valid", 2),
        ("stream_valid", 1),
        ("stream_payload", 0x32),
    ];
    p.check(
        &[
            waiting,
            &[
                ("lanes_payload", 0x3210),
                ("lanes_valid", 3),
                ("lanes_ready", 2),
                ("stream_valid", 1),
                ("stream_ready", 1),
                ("stream_payload", 0x32),
            ],
        ],
        None,
    );
    p.check(
        &[
            waiting,
            &[
                ("lanes_payload", 0x3210),
                ("lanes_valid", 3),
                ("stream_valid", 1),
                ("stream_payload", 0x10),
            ],
        ],
        Some("Stream payload changed"),
    );
    for (requests, accepts, valid, ready, diagnostic) in [
        (3, 3, 1, 1, "Arbiter accepted multiple streams"),
        (1, 2, 1, 1, "Arbiter accepted an inactive stream"),
        (1, 0, 0, 0, "Arbiter output valid disagrees"),
        (2, 0, 1, 1, "Arbiter input and output transfers disagree"),
        (2, 2, 1, 0, "Arbiter input and output transfers disagree"),
    ] {
        p.check(
            &[&[
                ("lanes_valid", requests),
                ("lanes_ready", accepts),
                ("stream_valid", valid),
                ("stream_ready", ready),
            ]],
            Some(diagnostic),
        );
    }
    p.check(
        &[&[
            ("lanes_payload", 0x563210),
            ("lanes_valid", 7),
            ("lanes_ready", 4),
            ("stream_valid", 1),
            ("stream_ready", 1),
            ("stream_payload", 0x10),
        ]],
        Some("Arbiter forwarded the wrong payload (expected 0x56, got 0x10)"),
    );
}
