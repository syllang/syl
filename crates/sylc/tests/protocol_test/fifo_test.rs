use super::*;
use std::collections::VecDeque;

#[test]
fn fifo_contracts_check_pre_edge_count_flags_and_oldest_word() {
    let p = Probe::new("fifo_test.syl", "FifoProbe");
    // Enumerate all 4^5 request sequences against an independent three-entry
    // reference. Includes wrap, simultaneous requests at both limits and
    // reset of nonempty queues. Request bits on a reset edge are ignored.
    let mut frames = Vec::new();
    for mut bits in 0..1024 {
        let mut queue = VecDeque::new();
        for i in 0..7 {
            let reset = i == 0;
            let push = reset || bits & 1 != 0;
            let pop = reset || bits & 2 != 0;
            if !reset {
                bits >>= 2;
            }
            let data = (i + 1) * 17;
            let mut edge = vec![
                ("rst", u64::from(reset)),
                ("push", u64::from(push)),
                ("pop", u64::from(pop)),
                ("wdata", data),
            ];
            if !reset {
                edge.push(("occupancy", queue.len() as u64));
                edge.push(("head", queue.front().copied().unwrap_or(0)));
                let accept = push && queue.len() < 3;
                if pop {
                    queue.pop_front();
                }
                if accept {
                    queue.push_back(data);
                }
            }
            frames.push(edge);
        }
    }
    p.check(&frames.iter().map(Vec::as_slice).collect::<Vec<_>>(), None);

    let first: Edge<'_> = &[("push", 1), ("wdata", 23)];
    let second: Edge<'_> = &[("push", 1), ("wdata", 42)];
    p.check(
        &[first, second, &[("reorder", 1), ("wdata", 42)]],
        Some("FIFO head mismatch (expected 0x17, got 0x2a)"),
    );
    p.check(
        &[
            first,
            second,
            &[("pop", 1)],
            &[("reorder", 1), ("wdata", 23)],
        ],
        Some("FIFO head mismatch (expected 0x2a, got 0x17)"),
    );
    for (pin, diagnostic) in [
        ("wrong_count", "FIFO occupancy expected 1, got 2"),
        ("wrong_empty", "FIFO empty flag mismatch"),
        ("wrong_full", "FIFO full flag mismatch"),
        ("hide_valid", "FIFO output valid mismatch"),
        ("block_input", "FIFO input ready mismatch"),
    ] {
        p.check(&[first, &[(pin, 1)]], Some(diagnostic));
    }

    // The handshake-level contract permits simultaneous full replacement,
    // checks stalled data and flushes even while a stale offer is present.
    let put: Edge<'_> = &[("put", 1), ("data_in", 1)];
    let replace: Edge<'_> = &[("offer", 1), ("take", 1), ("data_out", 1), ("put", 1)];
    p.check(
        &[
            put,
            &[],
            replace,
            &[("offer", 1), ("take", 1)],
            &[("occupied", 0)],
        ],
        None,
    );
    p.check(
        &[put, &[("clear", 1), ("offer", 1)], &[("occupied", 0)]],
        None,
    );
    p.check(&[put, put], Some("FIFO overflow"));
    p.check(&[&[("offer", 1)]], Some("FIFO offered a word while empty"));
    p.check(
        &[put, &[("take", 1)]],
        Some("FIFO removal without an offer"),
    );
    p.check(
        &[put, replace, &[("offer", 1), ("data_out", 1)]],
        Some("FIFO head mismatch (expected 0x0, got 0x1)"),
    );
}

#[test]
fn queue_count_must_represent_full_depth() {
    let file = std_root().join("contract/fifo.syl");
    let out = Command::new(env!("CARGO_BIN_EXE_sylc"))
        .args(["sim", "--std-root"])
        .arg(std_root())
        .arg(file)
        .args([
            "--top",
            "QueueOrder",
            "--param",
            "DEPTH=4",
            "--param",
            "T_WIDTH=8",
            "--param",
            "CNT_W=2",
            "--cycles",
            "0",
        ])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("QueueOrder CNT_W too small"), "{stderr}");
}
