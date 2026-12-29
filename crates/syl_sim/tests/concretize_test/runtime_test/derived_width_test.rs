use super::*;
use syl_elab::ElaborationOutput;

fn sources() -> ElaborationOutput {
    compile(&[
        ("std.stream", STREAM),
        ("std.cdc", CDC),
        ("std.mem", RAM),
        (
            "std.fifo",
            include_str!("../../../../../examples/std/fifo.syl"),
        ),
        (
            "std.pulse",
            include_str!("../../../../../examples/std/pulse.syl"),
        ),
    ])
}

fn params(d: &SimDesign) -> &BTreeMap<String, ParamValue> {
    &d.families[d.instances[0].template.0].parameters
}

#[test]
fn address_and_count_defaults_track_depth_with_explicit_overrides() {
    let output = sources();
    // A full FIFO needs to encode DEPTH. Its addresses only reach DEPTH - 1.
    for (depth, addr, count) in [
        (1, 1, 1),
        (2, 1, 2),
        (6, 3, 3),
        (8, 3, 4),
        (9, 4, 4),
        (17, 5, 5),
    ] {
        for top in [
            "SinglePortRam",
            "SimpleDualPortRam",
            "DualClockSdpRam",
            "DistributedRam",
            "ByteMaskedRam",
            "SyncFifo",
            "StreamSyncFifo",
        ] {
            let mut args = std_params(top);
            args.insert("DEPTH".into(), ParamValue::Nat(depth));
            let d = SimDesign::lower(&output, top, &args)
                .unwrap_or_else(|e| panic!("{top} {depth}: {e}"));
            assert_eq!(params(&d)["ADDR_W"], ParamValue::Nat(addr));
            if top.ends_with("Fifo") {
                assert_eq!(params(&d)["CNT_W"], ParamValue::Nat(count));
            }
            for port in d.top_ports() {
                let width = match port.name.as_str() {
                    "addr" | "waddr" | "raddr" => addr,
                    "count" => count,
                    _ => continue,
                };
                assert_eq!(d.signal(port.signal).width as u64, width);
            }
            args.insert("ADDR_W".into(), ParamValue::Nat(addr + 2));
            let d = SimDesign::lower(&output, top, &args).unwrap();
            assert_eq!(params(&d)["ADDR_W"], ParamValue::Nat(addr + 2));
            if addr > 1 {
                args.insert("ADDR_W".into(), ParamValue::Nat(addr - 1));
                let error = SimDesign::lower(&output, top, &args).unwrap_err();
                assert!(error.to_string().contains("ADDR_W too small"), "{error}");
            }
        }
    }
    for top in ["AsyncFifo", "StreamAsyncFifo"] {
        for depth in [1, 2, 4, 6, 8, 9, 16] {
            let mut args = std_params(top);
            args.insert("DEPTH".into(), ParamValue::Nat(depth));
            let result = SimDesign::lower(&output, top, &args);
            if depth >= 2 && depth.is_power_of_two() {
                assert_eq!(
                    params(&result.unwrap())["ADDR_W"],
                    ParamValue::Nat(depth.ilog2().into())
                );
            } else {
                assert!(
                    result
                        .unwrap_err()
                        .to_string()
                        .contains("DEPTH == 2^ADDR_W")
                );
            }
        }
    }
}

#[test]
fn pulse_duration_includes_the_trigger_cycle_at_width_boundaries() {
    let output = sources();
    for cycles in [1, 2, 3, 7, 8, 9, 16, 17] {
        let mut args = BTreeMap::from([("CYCLES".into(), ParamValue::Nat(cycles))]);
        let d = SimDesign::lower(&output, "PulseStretcher", &args).unwrap();
        let width = u64::from(cycles.ilog2()) + 1;
        assert_eq!(params(&d)["CNT_W"], ParamValue::Nat(width));
        let mut s = Simulator::new(&d);
        drive(&mut s, "trigger", 0);
        reset(&mut s);
        for i in 0..cycles + 2 {
            drive(&mut s, "trigger", u64::from(i == 0));
            tick(&mut s);
            expect(&s, "pulse", u64::from(i < cycles));
        }
        if width > 1 {
            args.insert("CNT_W".into(), ParamValue::Nat(width - 1));
            let error = SimDesign::lower(&output, "PulseStretcher", &args).unwrap_err();
            assert!(error.to_string().contains("CNT_W too small"), "{error}");
        }
    }
    let largest = BTreeMap::from([("CYCLES".into(), ParamValue::Nat(u64::MAX))]);
    let d = SimDesign::lower(&output, "PulseStretcher", &largest).unwrap();
    assert_eq!(params(&d)["CNT_W"], ParamValue::Nat(64));
    let zero = BTreeMap::from([("CYCLES".into(), ParamValue::Nat(0))]);
    let error = SimDesign::lower(&output, "PulseStretcher", &zero).unwrap_err();
    assert!(error.to_string().contains("CYCLES >= 1"), "{error}");
}
