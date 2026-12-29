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
        "example",
        include_str!("../../../examples/std_user/elastic_pipeline.syl"),
    ),
];

#[derive(Clone, Copy, Debug)]
struct Step {
    rst: bool,
    flush: bool,
    stall: bool,
    offer: bool,
    word: u64,
    ready: bool,
    cancel: bool,
    accept: bool,
    output: Option<u64>,
}

// Model accepted words by their earliest departure time in advancing cycles.
// A stalled output may leave, but its successor still needs an advancing edge
// to enter the vacant slot. No per-stage control from the RTL is reproduced.
fn trace(latency: u64) -> Vec<Step> {
    let mut steps = Vec::new();
    let mut queue = VecDeque::new();
    let mut time = 0;
    let mut earliest = 0;
    let mut pending = false;
    let mut word = 0;
    let mut random = 0x1bcd_8765_u32;
    for i in 0..(512 + 2 * latency) {
        random = random.wrapping_mul(1664525).wrapping_add(1013904223);
        let rst = i == 0 || i == 129;
        let flush = i == 97 || (130..512).contains(&i) && random.is_multiple_of(37);
        let stall = (80..84).contains(&i) || (120..512).contains(&i) && random & 16 != 0;
        let ready = !(50..512).contains(&i) || i == 82 || (i >= 120 && random & 32 != 0);
        let cancel = i == 80 || i == 97 || (120..512).contains(&i) && random.is_multiple_of(7);
        let offer = pending || i < 100 || (120..512).contains(&i) && random & 128 != 0;
        let clear = rst || flush;
        let output = queue
            .front()
            .and_then(|&(due, data)| (!clear && time >= due && time >= earliest).then_some(data));
        let retire = output.is_some() && (ready || cancel);
        let accept = !clear && !stall && (queue.len() < latency as usize || retire);
        steps.push(Step {
            rst,
            flush,
            stall,
            offer,
            word,
            ready,
            cancel,
            accept,
            output,
        });
        if clear {
            queue.clear();
        } else if retire {
            queue.pop_front();
            earliest = time + 1;
        }
        if offer && accept {
            queue.push_back((time + latency, word));
            word = (word + 0x12345) & 0xfffff;
        }
        pending = offer && !accept;
        time += u64::from(!stall);
    }
    assert!(queue.is_empty());
    assert!(
        steps
            .iter()
            .any(|s| s.output.is_some() && s.stall && s.cancel && !s.ready)
    );
    assert!(
        steps
            .iter()
            .any(|s| s.output.is_some() && !s.stall && !s.ready && !s.accept)
    );
    assert!(
        steps
            .iter()
            .any(|s| s.output.is_some() && s.cancel && s.accept && s.offer)
    );
    steps
}

#[test]
fn tagged_elastic_delays_match_a_queue_with_minimum_latency_in_native_and_rtl() {
    let output = fixture::compile(SOURCES);
    let sv = SystemVerilogBackend::new()
        .emit(output.hwir().unwrap())
        .unwrap();
    for latency in [1, 2, 3, 7, 16] {
        let params = BTreeMap::from([("LATENCY".into(), ParamValue::Nat(latency))]);
        let design = SimDesign::lower(&output, "TaggedDelay", &params).unwrap();
        assert_eq!(design.regs.len(), 2 * latency as usize);
        let mut sim = Simulator::new(&design);
        let mut bench = format!(
            r#"module bench;
        reg clk=0, rst, stall, flush, up_valid, down_ready, down_cancel;
        reg [19:0] up_payload;
        wire up_ready, up_cancel, down_valid;
        wire [19:0] down_payload;
        TaggedDelay #(.LATENCY({latency})) dut(.*);
        task automatic step(input integer n, input [5:0] drive,
            input [19:0] word, input [2:0] control, input [19:0] data);
            begin
                {{rst, flush, stall, up_valid, down_ready, down_cancel}} = drive;
                up_payload = word;
                #1;
                if ({{up_ready, up_cancel, down_valid}} !== control ||
                    (down_valid && down_payload !== data)) $fatal(1, "bad edge %0d", n);
                clk=1; #1; clk=0;
            end
        endtask
        initial begin
        "#
        );
        for (cycle, step) in trace(latency).into_iter().enumerate() {
            let mut inputs = 0;
            for (name, value) in [
                ("rst", step.rst),
                ("flush", step.flush),
                ("stall", step.stall),
                ("up_valid", step.offer),
                ("down_ready", step.ready),
                ("down_cancel", step.cancel),
            ] {
                inputs = (inputs << 1) | u8::from(value);
                sim.drive_named(name, Value::from_u64(1, value.into()))
                    .unwrap();
            }
            sim.drive_named("up_payload", Value::from_u64(20, step.word))
                .unwrap();
            sim.eval_comb().unwrap();
            let valid = step.output.is_some();
            for (port, expected) in [
                ("up_ready", Some(step.accept.into())),
                ("up_cancel", Some(0)),
                ("down_valid", Some(valid.into())),
                ("down_payload", step.output),
            ] {
                if let Some(value) = expected {
                    assert_eq!(
                        sim.read_named(port).unwrap().as_u64(),
                        Some(value),
                        "LATENCY={latency} cycle={cycle} {port} {step:?}"
                    );
                }
            }
            sim.tick("clk").unwrap();
            let control = (u8::from(step.accept) << 2) | u8::from(valid);
            writeln!(
                bench,
                "step({cycle}, {inputs}, {}, {control}, {});",
                step.word,
                step.output.unwrap_or(0)
            )
            .unwrap();
        }
        bench.push_str("$display(\"PASS\"); end endmodule");
        rtl::replay(&sv, &bench);
    }
}

#[test]
fn elastic_delay_rejects_empty_storage() {
    let output = fixture::compile(SOURCES);
    let params = BTreeMap::from([("LATENCY".into(), ParamValue::Nat(0))]);
    let error = SimDesign::lower(&output, "TaggedDelay", &params).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("ElasticDelay requires LATENCY >= 1"),
        "{error}"
    );
}
