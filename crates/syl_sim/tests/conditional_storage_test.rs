#[path = "../examples/fixtures/compile_test.rs"]
mod fixture;

use std::collections::BTreeMap;
use syl_emit::SystemVerilogBackend;
use syl_sim::{ParamValue, SimDesign, Simulator, Value};

#[test]
fn generated_branches_keep_local_updates_and_share_the_outer_update() {
    let src = "cell Probe<PIPE: bool = true, D: Domain>(
        clk: in Clock<D>, rst: in Reset<D>, x: in Bit, y: out Bit, z: out Bit,
    ) {
        reg outer: Bit reset(rst, 0)
        if PIPE {
            reg sample: Bit reset(rst, 0)
            next sample := x
            next outer := not x
            y := sample
        } else {
            reg inverted: Bit reset(rst, 0)
            next inverted := not x
            next outer := x
            y := inverted
        }
        z := outer
    }";
    let output = fixture::compile(&[("probe", src)]);
    let reads = output.metadata().unwrap().read_facts();
    assert_eq!(
        reads
            .iter()
            .filter(|read| read.source().starts_with("syl_next_outer_"))
            .count(),
        1,
        "both branches export the next value over one wire"
    );
    for enabled in [false, true] {
        let params = BTreeMap::from([("PIPE".into(), ParamValue::Bool(enabled))]);
        let d = SimDesign::lower(&output, "Probe", &params).unwrap();
        assert_eq!(d.regs.len(), 2);
        let mut s = Simulator::new(&d);
        for (reset, x) in [(true, 1), (false, 0), (false, 1), (false, 0), (true, 1)] {
            s.drive_named("rst", Value::from_u64(1, reset.into()))
                .unwrap();
            s.drive_named("x", Value::from_u64(1, x)).unwrap();
            s.tick("clk").unwrap();
            let y = if enabled { x } else { x ^ 1 };
            for (port, expected) in [("y", y), ("z", y ^ 1)] {
                assert_eq!(
                    s.read_named(port).unwrap().as_u64(),
                    Some(if reset { 0 } else { expected }),
                    "PIPE={enabled}, rst={reset}, x={x}, port={port}"
                );
            }
        }
    }
    let sv = SystemVerilogBackend::new()
        .emit(output.hwir().unwrap())
        .unwrap();
    assert!(sv.contains("sample <= x;"), "{sv}");
    assert_eq!(sv.matches("always @(posedge").count(), 3, "{sv}");
}

#[test]
fn next_evaluates_aliases_where_the_update_is_written() {
    let src = "cell Alias<PIPE: bool = true, D: Domain>(
        clk: in Clock<D>, rst: in Reset<D>, x: in Bit, y: out Bit, z: out Bit,
    ) {
        reg direct: Bit reset(rst, 0)
        reg conditional: Bit reset(rst, 0)
        let inverted = not x
        next direct := inverted
        if PIPE {
            let local = not inverted
            next conditional := local
        } else {
            next conditional := inverted
        }
        y := direct
        z := conditional
    }";
    let output = fixture::compile(&[("probe", src)]);
    for enabled in [false, true] {
        let params = BTreeMap::from([("PIPE".into(), ParamValue::Bool(enabled))]);
        let d = SimDesign::lower(&output, "Alias", &params).unwrap();
        let mut s = Simulator::new(&d);
        for (reset, x) in [(true, 1), (false, 0), (false, 1), (false, 0)] {
            s.drive_named("rst", Value::from_u64(1, reset.into()))
                .unwrap();
            s.drive_named("x", Value::from_u64(1, x)).unwrap();
            s.tick("clk").unwrap();
            for (port, expected) in [("y", x ^ 1), ("z", if enabled { x } else { x ^ 1 })] {
                assert_eq!(
                    s.read_named(port).unwrap().as_u64(),
                    Some(if reset { 0 } else { expected })
                );
            }
        }
    }
    let sv = SystemVerilogBackend::new()
        .emit(output.hwir().unwrap())
        .unwrap();
    assert!(!sv.contains("inverted") && !sv.contains("local"), "{sv}");
}
