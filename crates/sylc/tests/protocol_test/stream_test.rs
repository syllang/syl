use super::*;

#[test]
fn stream_and_user_contracts_cover_stalls_acceptance_and_reset() {
    let p = Probe::new("stream_test.syl", "StreamProbe");
    let push: Edge<'_> = &[("up_valid", 1), ("up_payload", 128)];
    let stalled: Edge<'_> = &[
        ("up_valid", 1),
        ("up_payload", 42),
        ("down_valid", 1),
        ("down_payload", 128),
    ];
    let accept: Edge<'_> = &[("down_ready", 1), ("down_valid", 1), ("down_payload", 128)];
    p.check(
        &[
            push,
            stalled,
            &[("up_ready", 0)],
            accept,
            &[("down_ready", 1), ("down_valid", 1), ("down_payload", 42)],
            &[("down_valid", 0)],
        ],
        None,
    );
    p.check(
        &[
            push,
            stalled,
            &[("rst", 1), ("withdraw", 1)],
            &[("down_valid", 0)],
        ],
        None,
    );
    p.check(
        &[push, stalled, &[("corrupt", 1)]],
        Some("Stream payload changed during stall (0x80 -> 0x00, ready=0)"),
    );
    p.check(
        &[push, stalled, &[("corrupt", 1), ("down_ready", 1)]],
        Some("Stream payload changed during stall (0x80 -> 0x00, ready=1)"),
    );
    p.check(
        &[push, stalled, &[("withdraw", 1)]],
        Some("Stream valid dropped"),
    );

    let urgent: Edge<'_> = &[
        ("packet_valid", 1),
        ("packet_payload", 129),
        ("packet_ready", 0),
        ("peer_valid", 1),
        ("peer_payload", 129),
    ];
    p.check(
        &[
            urgent,
            urgent,
            &[
                ("packet_valid", 1),
                ("packet_payload", 129),
                ("peer_ready", 1),
                ("packet_ready", 1),
                ("peer_valid", 1),
                ("peer_payload", 129),
            ],
            &[],
        ],
        None,
    );
    for ready in 0..=1 {
        p.check(
            &[
                urgent,
                &[
                    ("packet_valid", 1),
                    ("packet_payload", 1),
                    ("peer_ready", ready),
                ],
            ],
            Some(&format!(
                "Stream payload changed during stall (0x81 -> 0x01, ready={ready})"
            )),
        );
    }
    p.check(
        &[&[("packet_valid", 1), ("packet_payload", 128)]],
        Some("Urgent packet needs a tag"),
    );
}

#[test]
fn taps_keep_their_read_only_capabilities() {
    let work = SimulationDir::new("tap");
    for (view, diagnostic) in [
        ("tap", "up.ready is not drivable"),
        ("sink", "up.ready is not readable"),
    ] {
        let source = format!(
            "use std.contract.StreamStable
            use std.stream.Stream
            cell Bad<D: Domain>(clk: in Clock<D>, rst: in Reset<D>, up: in Stream<Bit>.{view}) {{
                up.ready := 1
                place StreamStable<Bit, D>(clk: clk, rst: rst,
                    valid: up.valid, ready: up.ready, payload: up.payload)
            }}"
        );
        fs::write(work.0.join("bad_test.syl"), source).unwrap();
        let out = Command::new(env!("CARGO_BIN_EXE_sylc"))
            .current_dir(&work.0)
            .args(["check", "--std-root"])
            .arg(std_root())
            .arg("bad_test.syl")
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(1));
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(stderr.contains(diagnostic), "{stderr}");
    }
}
