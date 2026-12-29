#[path = "../examples/fixtures/compile_test.rs"]
mod fixture;
#[path = "bench_test/import_test.rs"]
mod import_test;
#[path = "bench_test/observation_test.rs"]
mod observation_test;
#[path = "bench_test/observers_test.rs"]
mod observers_test;
#[path = "bench_test/replay_test.rs"]
mod replay_test;
#[path = "bench_test/report_compatibility_test.rs"]
mod report_compatibility_test;
#[path = "bench_test/reset_test.rs"]
mod reset_test;
#[path = "bench_test/validation_test.rs"]
mod validation_test;

use serde_json::{Value as Json, json};
use syl_sim::{
    SimDesign, Simulator, Value,
    bench::{RunOptions, TestPlan, TestReport},
};

const COUNTER: &str =
    "cell Counter<W: nat = 4,>(clk:in Clock,rst:in Reset,en:in Bit)->count:UInt<W> {
    reg q:UInt<W> reset(rst,0)
    next q:=select priority {en=>q+1,default=>q,}
    count:=q
}";

const TOGGLE: &str = "cell Toggle(clk:in Clock,rst:in Reset,valid:in Bit)->ready:Bit {
    reg q:Bit reset(rst,0)
    next q:=not q
    ready:=q
}";

fn parse(doc: &Json) -> TestPlan {
    TestPlan::parse(&serde_json::to_vec(doc).unwrap()).unwrap()
}

fn prepare(source: &str, doc: Json) -> (TestPlan, SimDesign) {
    let plan = parse(&doc);
    let output = fixture::compile(&[("bench", source)]);
    let design = plan.design(output.hwir().unwrap()).unwrap();
    (plan, design)
}

fn run(source: &str, doc: Json) -> TestReport {
    let (plan, design) = prepare(source, doc);
    plan.compile(&design).unwrap().run(capture()).unwrap()
}

fn capture() -> RunOptions {
    RunOptions {
        capture: true,
        ..Default::default()
    }
}

fn counter(steps: Json) -> Json {
    json!({"schema_version":1,"top":"Counter","clocks":{"clk":{"period":1}},
           "resets":{"rst":{"ticks":1}},"steps":steps})
}

#[test]
fn steps_hold_drives_and_wait_until_the_last_allowed_tick() {
    let mut doc = counter(json!([
        {"ticks":2,"drive":{"en":false},"expect":{"count":0}},
        {"drive":{"en":true},"wait":{"until":{"count":2},"timeout":4},"expect":{"count":"10"}},
        {"ticks":2,"repeat":2},
        {"expect":{"count":0}}
    ]));
    doc["clocks"]["clk"] = json!({"period":2,"phase":1});
    doc["resets"]["rst"]["ticks"] = json!(2);
    doc["params"] = json!({"W":2});
    let result = run(COUNTER, doc);
    assert_eq!(result.status, "PASS", "{result:?}");
    assert_eq!((result.ticks, result.cycles, result.checks), (11, 5, 4));
    let replay = serde_json::to_value(result.stimulus).unwrap();
    assert_eq!(replay[0], json!({"drive":{"en":"0","rst":"1"}}));
    assert_eq!(replay[1], json!({"clocks":["clk"],"expect":{"count":"00"}}));
    assert_eq!(replay[2], json!({"drive":{"en":"1","rst":"0"}}));
    assert_eq!(replay[5], json!({"clocks":["clk"],"expect":{"count":"10"}}));
    assert_eq!(replay[10], json!({"expect":{"count":"00"}}));
}

#[test]
fn simultaneous_domains_sample_old_state_and_inactive_ticks_preserve_it() {
    let source = include_str!("../../../examples/std/cdc.syl");
    let doc = json!({
        "schema_version":1,"top":"PulseSynchronizer",
        "clocks":{"src_clk":{"period":2},"dst_clk":{"period":3}},
        "resets":{"src_rst":{"ticks":1},"dst_rst":{"ticks":2}},
        "steps":[
            {"ticks":6,"drive":{"src_pulse":0},"expect":{"dst_pulse":0}},
            {"drive":{"src_pulse":1},"expect":{"dst_pulse":0}},
            {"ticks":5,"drive":{"src_pulse":0},"expect":{"dst_pulse":0}},
            {"expect":{"dst_pulse":1}},
            {"ticks":3,"expect":{"dst_pulse":0}}
        ]
    });
    let result = run(source, doc);
    assert_eq!(result.status, "PASS", "{result:?}");
    assert_eq!((result.ticks, result.cycles), (16, 11));
    assert_eq!(result.stimulus[6].clocks, ["dst_clk", "src_clk"]);
    assert_eq!(result.stimulus[1].drive["src_rst"], "0");
    assert_eq!(result.stimulus[2].drive["dst_rst"], "0");
}

#[test]
fn asynchronous_active_low_reset_applies_before_first_clock() {
    let result = run(
        include_str!("../../../examples/std/cdc.syl"),
        json!({
            "schema_version":1,"top":"Sync2FFAsyncLow",
            "clocks":{"dst_clk":{"period":2,"phase":1}},
            "resets":{"dst_rst_n":{"ticks":1}},
            "steps":[{"drive":{"async_in":1},"expect":{"sync_out":0}},
                     {"expect":{"sync_out":0}},
                     {"ticks":2,"expect":{"sync_out":1}}]
        }),
    );
    assert_eq!(result.status, "PASS", "{result:?}");
    assert_eq!(result.stimulus[0].drive["dst_rst_n"], "0");
    assert_eq!(result.stimulus[1].drive["dst_rst_n"], "1");
    assert_eq!(result.cycles, 2);
}

#[test]
fn handshake_observes_ready_before_the_edge_and_consumes_one_transfer() {
    let mut doc = counter(json!([
        {"drive":{"valid":0}},
        {"drive":{"valid":1},"handshake":{"valid":"valid","ready":"ready","clock":"clk","timeout":2},
         "expect":{"ready":false}}
    ]));
    doc["top"] = json!("Toggle");
    let result = run(TOGGLE, doc.clone());
    assert_eq!(result.status, "PASS", "{result:?}");
    assert_eq!((result.ticks, result.cycles, result.checks), (3, 3, 2));
    doc["steps"][1]["handshake"]["timeout"] = json!(1);
    let result = run(TOGGLE, doc);
    let failure = result.failure.unwrap();
    assert_eq!(failure.code, "E_TEST_TIMEOUT");
    assert_eq!((failure.step, failure.tick, result.cycles), (1, 1, 2));
    assert!(failure.message.contains("ready"));
}

#[test]
fn first_mismatch_is_located_and_stops_later_steps() {
    let result = run(
        COUNTER,
        counter(json!([
            {"drive":{"en":1}}, {"repeat":3,"expect":{"count":1}}, {"ticks":1000}
        ])),
    );
    assert_eq!(result.status, "FAIL");
    assert_eq!(result.stimulus.len(), 3);
    let f = result.failure.unwrap();
    assert_eq!(f.code, "E_TEST_EXPECT");
    assert_eq!((f.step, f.iteration, f.tick, f.phase), (1, 1, 2, "post"));
    assert_eq!(f.path.as_deref(), Some("Counter.count"));
    assert_eq!(f.expected.as_deref(), Some("0001"));
    assert_eq!(f.observed.as_deref(), Some("0010"));
    assert!(f.span.is_some());
    assert_eq!(result.stimulus[2].expect["count"], "0001");
    let result = run(
        COUNTER,
        counter(json!([
            {"drive":{"en":1}}, {"wait":{"until":{"count":3},"timeout":2}}
        ])),
    );
    assert_eq!(result.failure.unwrap().code, "E_TEST_TIMEOUT");
    assert_eq!(result.stimulus[2].expect["count"], "0011");
}

#[test]
fn seeded_random_is_repeatable_bounded_and_held_across_ticks() {
    let source = "cell Top(i:in UInt<64>,j:in UInt<4>)->y:Bit {y:=1}";
    let plan = parse(&json!({
        "schema_version":1,"top":"Top","seed":42,
        "steps":[{"ticks":3,"repeat":100,"random":{
            "i":{"min":0,"max":u64::MAX,"hold":true},
            "j":{"min":3,"max":7}
        },"expect":{"y":1}}]
    }));
    let output = fixture::compile(&[("top", source)]);
    let design = plan.design(output.hwir().unwrap()).unwrap();
    let test = plan.compile(&design).unwrap();
    let result = test.run(capture()).unwrap();
    assert_eq!(result, test.run(capture()).unwrap());
    assert_eq!(result.status, "PASS");
    assert_eq!(result.seed, 42);
    assert_eq!(result.checks, 100);
    let alternate = test
        .run(RunOptions {
            seed: Some(43),
            ..capture()
        })
        .unwrap();
    assert_ne!(alternate.stimulus, result.stimulus);
    assert_eq!(
        result.stimulus[0].drive["i"],
        format!("{:064b}", syl_sim::batch_stimulus_word(42, 0, 1, 0, 0))
    );
    for (i, step) in result.stimulus.iter().enumerate() {
        assert_eq!(step.drive.contains_key("i"), i % 3 == 0);
        assert!((3..=7).contains(&u8::from_str_radix(&step.drive["j"], 2).unwrap()));
    }
    assert!(
        !serde_json::to_value(&result)
            .unwrap()
            .as_object()
            .unwrap()
            .contains_key("stimulus")
    );
}

#[test]
fn exact_bits_preserve_unknowns_and_high_impedance_above_word_width() {
    let bits = "01xz".repeat(18);
    let result = run(
        "cell Wide(i:in UInt<72>,p:inout Bit,y:out UInt<72>){p:=z() y:=i}",
        json!({
            "schema_version":1,"top":"Wide",
            "steps":[{"drive":{"i":bits.to_uppercase(),"p":"z"},"expect":{"y":bits,"p":"z"}}]
        }),
    );
    assert_eq!(result.status, "PASS", "{result:?}");
    assert_eq!(result.stimulus[0].drive["i"], bits);
    assert_eq!(result.stimulus[0].expect["p"], "z");
    assert_eq!(result.cycles, 0);
}

#[test]
fn enabled_hardware_assertions_count_and_unknowns_do_not_pass() {
    let source = "cell Guard(clk:in Clock,rst:in Reset,i:in Bit) {
        reg q:Bit reset(rst,0)
        next q:=i
        assert(i)
    }";
    let mut doc = counter(json!([{"drive":{"i":1}}, {"ticks":2}]));
    doc["top"] = json!("Guard");
    let result = run(source, doc.clone());
    assert_eq!(result.status, "PASS");
    assert_eq!((result.assertions, result.checks), (2, 0));
    doc["steps"][1] = json!({"drive":{"i":0}});
    let result = run(source, doc.clone());
    let f = result.failure.unwrap();
    assert_eq!(f.code, "E_TEST_ASSERT");
    assert_eq!((f.tick, f.phase, result.cycles), (1, "rising", 1));
    assert_eq!(
        &source[f.span.unwrap().start..f.span.unwrap().end],
        "assert(i)"
    );
    doc["steps"][1] = json!({"drive":{"i":"x"}});
    let result = run(source, doc.clone());
    assert_eq!(result.failure.unwrap().code, "E_TEST_UNKNOWN");
    doc["steps"] = json!([{"drive":{"i":0}}]);
    let result = run(source, doc);
    assert_eq!(result.failure.unwrap().code, "E_TEST_EMPTY");
    let output = fixture::compile(&[("guard", source)]);
    let design = SimDesign::lower(&output, "Guard", &Default::default()).unwrap();
    let mut sim = Simulator::new(&design);
    sim.drive_named("rst", Value::zero(1)).unwrap();
    sim.tick("clk").unwrap();
}
