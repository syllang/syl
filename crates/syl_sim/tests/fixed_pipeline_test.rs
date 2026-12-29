#[path = "../examples/fixtures/compile_test.rs"]
mod fixture;
#[path = "fixtures/rtl_test.rs"]
mod rtl;

use std::{
    collections::{BTreeMap, VecDeque},
    fmt::Write,
};
use syl_emit::SystemVerilogBackend;
use syl_sim::{ParamValue, SimDesign, Simulator, Value};

const SOURCES: &[(&str, &str)] = &[
    (
        "std.stream",
        include_str!("../../../examples/std/stream.syl"),
    ),
    ("std.stage", include_str!("../../../examples/std/stage.syl")),
    (
        "std.pipeline",
        include_str!("../../../examples/std/pipeline.syl"),
    ),
    (
        "fixed",
        include_str!("../../../examples/std_user/fixed_pipeline.syl"),
    ),
    (
        "aligned",
        include_str!("../../../examples/mvp/aligned_pipeline.syl"),
    ),
];

fn observe(sim: &Simulator<'_>, word: Option<u64>, depth: usize, cycle: usize) {
    for (port, expected) in [
        ("valid", Some(word.is_some().into())),
        ("out_tag", word.map(|w| w >> 16)),
        ("out_data", word.map(|w| w & 0xffff)),
    ] {
        if let Some(value) = expected {
            assert_eq!(
                sim.read_named(port).unwrap().as_u64(),
                Some(value),
                "depth={depth} cycle={cycle} {port}"
            );
        }
    }
}

#[test]
fn aligned_sidebands_and_parametric_delays_match_advancing_history_in_native_and_rtl() {
    let output = fixture::compile(SOURCES);
    let sv = SystemVerilogBackend::new()
        .emit(output.hwir().unwrap())
        .unwrap();
    for (top, depth) in [
        ("AlignedPipeline", 2_usize),
        ("FixedDelay", 1),
        ("FixedDelay", 2),
        ("FixedDelay", 3),
        ("FixedDelay", 5),
        ("FixedDelay", 16),
    ] {
        let mut params = BTreeMap::new();
        let mut instance = top.to_owned();
        if top == "FixedDelay" {
            params.insert("LATENCY".into(), ParamValue::Nat(depth as u64));
            write!(instance, " #(.LATENCY({depth}))").unwrap();
        }
        let design = SimDesign::lower(&output, top, &params).unwrap();
        let mut sim = Simulator::new(&design);
        let mut bench = format!(
            r#"module bench;
        reg clk=0, rst, stall, flush, present;
        reg [15:0] data;
        reg [3:0] tag;
        wire valid;
        wire [15:0] out_data;
        wire [3:0] out_tag;
        {instance} dut(.*);
        task automatic verify(input integer n, input [20:0] reference);
            if (valid !== reference[20] || (valid && {{out_tag, out_data}} !== reference[19:0]))
                $fatal(1, "mismatch at edge %0d", n);
        endtask
        task automatic step(input integer n, input [3:0] control, input [19:0] word,
                            input [20:0] prior, input [20:0] expected);
            begin
                {{rst, flush, stall, present}} = control;
                {{tag, data}} = word;
                #1; if (n > 0) verify(n, prior);
                clk=1; #1; verify(n, expected);
                clk=0; #1;
            end
        endtask
        initial begin
        "#
        );
        let mut history = VecDeque::from(vec![None; depth]);
        let mut random = 0x16d3_983e_u32;
        for cycle in 0..(384 + depth) {
            random = random.wrapping_mul(1664525).wrapping_add(1013904223);
            let rst = cycle == 0 || cycle == 121;
            let flush = cycle == 53 || cycle >= 124 && random.is_multiple_of(29);
            let stall = (25..42).contains(&cycle)
                || (51..57).contains(&cycle)
                || (96..384).contains(&cycle) && random & 8 != 0;
            let present = cycle < 384 && (cycle < 80 || random & 128 != 0);
            let word = u64::from(random >> 12);
            let mut control = 0;
            for (port, bit) in [
                ("rst", rst),
                ("flush", flush),
                ("stall", stall),
                ("present", present),
            ] {
                control = (control << 1) | u8::from(bit);
                sim.drive_named(port, Value::from_u64(1, bit.into()))
                    .unwrap();
            }
            sim.drive_named("data", Value::from_u64(16, word & 0xffff))
                .unwrap();
            sim.drive_named("tag", Value::from_u64(4, word >> 16))
                .unwrap();
            sim.eval_comb().unwrap();
            let prior = history[0];
            if cycle > 0 {
                observe(&sim, prior, depth, cycle);
            }
            // The output samples the input from the Nth most recent advancing edge.
            if rst || flush {
                history.make_contiguous().fill(None);
            } else if !stall {
                history.pop_front();
                history.push_back(present.then_some(word));
            }
            sim.tick("clk").unwrap();
            observe(&sim, history[0], depth, cycle);
            let packed = |w: Option<u64>| w.map_or(0, |v| (1 << 20) | v);
            writeln!(
                bench,
                "step({cycle}, {control}, {word}, {}, {});",
                packed(prior),
                packed(history[0])
            )
            .unwrap();
        }
        assert!(history.iter().all(Option::is_none));
        bench.push_str("$display(\"PASS\"); end endmodule");
        rtl::replay(&sv, &bench);
    }
}

#[test]
fn fixed_delay_rejects_empty_storage() {
    let output = fixture::compile(SOURCES);
    let params = BTreeMap::from([("LATENCY".into(), ParamValue::Nat(0))]);
    let error = SimDesign::lower(&output, "FixedDelay", &params).unwrap_err();
    assert!(
        error.to_string().contains("Delay requires LATENCY >= 1"),
        "{error}"
    );
}
