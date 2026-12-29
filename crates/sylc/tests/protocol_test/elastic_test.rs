use super::*;

const SEND: u8 = 1;
const READY: u8 = 2;
const CANCEL: u8 = 4;
const STALL: u8 = 8;
const FLUSH: u8 = 16;

// Model every slot independently. The checker tracks only accepted word
// order and earliest arrival times, so the two models have distinct state.
fn reference(drives: &[u8]) -> Vec<Vec<(&'static str, u64)>> {
    let mut frames: Vec<_> = drives
        .iter()
        .enumerate()
        .map(|(i, &bits)| {
            let pin = |flag| u64::from(bits & flag != 0);
            vec![
                ("valid", pin(SEND)),
                ("payload", i as u64 & 255),
                ("ready", pin(READY)),
                ("cancel", pin(CANCEL)),
                ("stall", pin(STALL)),
                ("flush", pin(FLUSH)),
                ("cancel3", 0),
            ]
        })
        .collect();
    for (depth, ready, valid, data) in [
        (1, "ready1", "valid1", "data1"),
        (3, "ready3", "valid3", "data3"),
        (4, "ready4", "valid4", "data4"),
    ] {
        let mut slots = vec![None; depth];
        for (edge, (&pins, frame)) in drives.iter().zip(&mut frames).enumerate() {
            let release = pins & (READY | CANCEL) != 0;
            let stall = pins & STALL != 0;
            let flush = pins & FLUSH != 0;
            let offer = slots[depth - 1].filter(|_| !flush);
            let mut room = release;
            for i in (0..depth).rev() {
                room |= slots[i].is_none();
                if flush || (stall && release && i == depth - 1) {
                    slots[i] = None;
                } else if !stall && room {
                    slots[i] = if i > 0 {
                        slots[i - 1]
                    } else {
                        (pins & SEND != 0).then_some(edge as u64 & 255)
                    };
                }
            }
            frame.push((ready, u64::from(!flush && !stall && room)));
            frame.push((valid, u64::from(offer.is_some())));
            frame.push((data, offer.unwrap_or(0)));
        }
    }
    frames
}

#[test]
fn elastic_pipeline_checks_exact_timing_bubbles_order_and_flush() {
    let p = Probe::new("elastic_test.syl", "ElasticProbe");
    let mut drives = vec![
        SEND,
        SEND,
        SEND,
        SEND,
        STALL,
        STALL | CANCEL,
        STALL,
        SEND,
        SEND | CANCEL,
        SEND | READY,
        SEND | STALL | FLUSH,
        SEND,
        0,
        0,
        0,
        READY,
    ];
    // Exercise sustained overload, then all adjacent pairs of control patterns.
    drives.extend([SEND; 24]);
    drives.extend([READY; 24]);
    for a in 0..32 {
        for b in 0..32 {
            drives.extend([a, b]);
        }
    }
    p.check(
        &reference(&drives)
            .iter()
            .map(Vec::as_slice)
            .collect::<Vec<_>>(),
        None,
    );
    let bad = |events: &[u8], pin, value, diagnostic| {
        let mut frames = reference(events);
        let last = frames.last_mut().unwrap();
        let (_, observed) = last.iter_mut().find(|(key, _)| *key == pin).unwrap();
        assert_ne!(*observed, value, "mutation must change the trace");
        *observed = value;
        p.check(
            &frames.iter().map(Vec::as_slice).collect::<Vec<_>>(),
            Some(diagnostic),
        );
    };
    bad(&[SEND], "cancel3", 1, "Elastic delay cancelled an input");
    bad(&[STALL], "ready3", 1, "Elastic delay ready disagrees");
    bad(
        &[SEND, SEND, SEND, FLUSH],
        "valid3",
        1,
        "Elastic delay exposed a handshake during flush",
    );
    bad(
        &[SEND, 0],
        "valid3",
        1,
        "Elastic delay output timing mismatch",
    );
    bad(
        &[SEND, 0, 0, 0],
        "valid3",
        0,
        "Elastic delay output timing mismatch",
    );
    bad(
        &[SEND, SEND, SEND, STALL | CANCEL, 0, 0],
        "valid3",
        0,
        "Elastic delay output timing mismatch",
    );
    bad(
        &[SEND, SEND, SEND, CANCEL, 0],
        "data3",
        0,
        "FIFO head mismatch",
    );
}
