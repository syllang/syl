use super::*;

const OFFER: u8 = 1;
const READY: u8 = 2;
const CANCEL: u8 = 4;
const STALL: u8 = 8;
const FLUSH: u8 = 16;
const RESET: u8 = 32;

#[test]
fn registered_maps_capture_each_result_once_and_hold_it_until_retirement() {
    let p = Probe::new("registered_map_test.syl", "RegisteredMapProbe");
    // Full throughput, sustained backpressure, then every control combination
    // with an empty and a full slot. Drain each case to expose stale words.
    let mut inputs = vec![OFFER | READY; 128];
    inputs.extend([OFFER; 32]);
    inputs.extend([READY, READY]);
    for full in [false, true] {
        for bits in 0..64 {
            inputs.push(RESET);
            if full {
                inputs.push(OFFER);
            }
            inputs.extend([bits, READY, READY]);
        }
    }
    for controlled in [false, true] {
        let (send, input, ack, ready, valid, output) = if controlled {
            (
                "up_valid",
                "up_payload",
                "up_ready",
                "down_ready",
                "down_valid",
                "down_payload",
            )
        } else {
            (
                "src_valid",
                "src_payload",
                "src_ready",
                "dst_ready",
                "dst_valid",
                "dst_payload",
            )
        };
        let mut frames = Vec::new();
        let mut pending = None;
        let mut queued = None;
        for (i, &bits) in inputs.iter().enumerate() {
            let reset = bits & RESET != 0;
            let clear = reset || (controlled && bits & FLUSH != 0);
            let halted = controlled && bits & STALL != 0;
            let retire = bits & READY != 0 || (controlled && bits & CANCEL != 0);
            let offset = (i as u64 * 53 + 7) & 255;
            // Keep a blocked offer stable while changing the side input.
            if bits & OFFER != 0 {
                pending.get_or_insert((i as u64 * 31 + 129) & 255);
            }
            let offered = queued.filter(|_| !clear);
            if clear || retire {
                queued = None;
            }
            let accept = !clear && !halted && queued.is_none();
            let mut frame = vec![
                ("rst", u64::from(reset)),
                ("offset", offset),
                ("stall", u64::from(bits & STALL != 0)),
                ("flush", u64::from(bits & FLUSH != 0)),
                ("down_cancel", u64::from(bits & CANCEL != 0)),
                ("up_cancel", 0),
                (send, u64::from(pending.is_some())),
                (input, pending.unwrap_or_default()),
                (ready, u64::from(bits & READY != 0)),
                (ack, u64::from(accept)),
                (valid, u64::from(offered.is_some())),
            ];
            if let Some(data) = offered {
                frame.push((output, data));
            }
            frames.push(frame);
            if reset {
                pending = None;
            } else if accept {
                queued = pending.take().map(|word| word + offset);
            }
        }
        assert!(pending.is_none() && queued.is_none());
        p.check(&frames.iter().map(Vec::as_slice).collect::<Vec<_>>(), None);
    }
}

#[test]
fn registered_maps_require_matching_payload_types_driven_returns_and_a_single_domain() {
    let source = include_str!("registered_map_test.syl");
    let work = SimulationDir::new("bad_map");
    let check = |bad: String, code: &str, detail: &str| {
        assert_ne!(bad, source);
        fs::write(work.0.join("bad_test.syl"), bad).unwrap();
        let out = Command::new(env!("CARGO_BIN_EXE_sylc"))
            .current_dir(&work.0)
            .args(["check", "--std-root"])
            .arg(std_root())
            .arg("bad_test.syl")
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(1));
        let error = String::from_utf8_lossy(&out.stderr);
        assert!(error.contains(code) && error.contains(detail), "{error}");
    };
    let mapped = "zext<9>(src.payload) + zext<9>(offset)";
    for (expr, ty) in [
        ("src.payload", "UInt<8>"),
        ("as_sint(zext<9>(src.payload))", "SInt<9>"),
    ] {
        check(
            source.replace(mapped, expr),
            "E_MIDDLE_TYPE_MISMATCH",
            &format!("expected UInt<9>, got {ty}"),
        );
    }
    for (drive, pin) in [
        ("plain.ready := dst.ready", "plain_ready"),
        ("controlled.cancel := down.cancel", "controlled_cancel"),
    ] {
        check(source.replace(drive, ""), "E_MIDDLE_UNDRIVEN_READ", pin);
    }
    check(
        source.replace("mapped_payload: zext<9>(up.payload) + zext<9>(offset),", ""),
        "E_MIDDLE_MISSING_INPUT",
        "mapped_payload",
    );
    check(
        source.replace(
            "src: in Stream<UInt<8>>.sink",
            "src: in Stream<UInt<8>>.source",
        ),
        "E_MIDDLE_NOT_READABLE",
        "src.payload",
    );
    let other = source.replace("D: Domain>", "D: Domain, Other: Domain>");
    check(
        other.replace("Reset<D>", "Reset<Other>"),
        "E_MIDDLE_TYPE_MISMATCH",
        "expected Reset<D>",
    );
    let crossing = other
        .replace("clk: in Clock<D>,", "clk: in Clock<D>, other: in Clock<Other>, other_rst: in Reset<Other>,")
        .replace("    let controlled", "    reg foreign: UInt<8> reset(other_rst, 0)\n    next foreign := offset\n    let controlled");
    for result in ["up", "src"] {
        check(
            crossing.replace(
                &format!("{result}.payload) + zext<9>(offset)"),
                &format!("{result}.payload) + zext<9>(foreign)"),
            ),
            "E_MIDDLE_CDC_VIOLATION",
            "mapped_payload",
        );
    }
}
