use super::*;

const ALWAYS_READY: &str = "cell Top(clk:in Clock,rst:in Reset,valid:in Bit)->ready:Bit {
    reg q:Bit reset(rst,0)
    next q:=valid
    ready:=1
    assert(not q)
}";

fn handshake_plan() -> Json {
    json!({
        "schema_version":1, "top":"Top",
        "clocks":{"clk":{"period":1}}, "resets":{"rst":{"ticks":1}},
        "scoreboards":{"transfers":{"clock":"clk","when":{"valid":1,"ready":1},"port":"ready","expected":[1]}},
        "steps":[{"drive":{"valid":1},"handshake":{"clock":"clk","valid":"valid","ready":"ready","timeout":3}}]
    })
}

#[test]
fn synchronous_reset_must_reach_each_consumer_clock() {
    let output = fixture::compile(&[("top", ALWAYS_READY)]);
    let design = SimDesign::lower(&output, "Top", &Default::default()).unwrap();
    let mut doc = handshake_plan();
    doc["clocks"]["clk"] = json!({"period":3,"phase":2});
    let err = parse(&doc).compile(&design).unwrap_err();
    assert_eq!(err.field, "resets.rst");
    assert!(err.message.contains("before the first pulse of clk"));
    doc["resets"]["rst"]["ticks"] = json!(3);
    doc["steps"][0]["handshake"]["timeout"] = json!(6);
    let result = run(ALWAYS_READY, doc);
    assert_eq!(result.status, "PASS", "{result:?}");
    assert_eq!((result.ticks, result.cycles), (6, 2));
}

#[test]
fn reset_cannot_accept_a_transfer_or_consume_a_scoreboard_item() {
    let mut doc = handshake_plan();
    let result = run(ALWAYS_READY, doc.clone());
    assert_eq!(result.status, "PASS");
    assert_eq!((result.ticks, result.cycles, result.assertions), (2, 2, 1));
    assert_eq!(result.scoreboards["transfers"].matched, 1);
    doc["steps"][0]["handshake"]["timeout"] = json!(1);
    let result = run(ALWAYS_READY, doc.clone());
    assert_eq!(result.failure.unwrap().code, "E_TEST_TIMEOUT");
    assert_eq!(result.scoreboards["transfers"].observed, 0);
    doc.as_object_mut().unwrap().remove("scoreboards");
    doc["steps"][0] = json!({"drive":{"valid":1},"expect":{"ready":1}});
    assert_eq!(run(ALWAYS_READY, doc).status, "PASS");
}

#[test]
fn transfer_masks_follow_the_declared_domain_and_reset_polarity() {
    let source = "cell Top<A:Domain,B:Domain>(
        clk:in Clock<A>,rst:in Reset<A,Sync,ActiveLow>,
        other:in Clock<B>,hold:in Reset<B>,valid:in Bit
    )->ready:Bit {
        reg q:Bit reset(rst,0)
        reg r:Bit reset(hold,0)
        next q:=valid
        next r:=valid
        ready:=1
    }";
    let mut doc = handshake_plan();
    doc["clocks"]["other"] = json!({"period":2});
    doc["resets"]["hold"] = json!({"ticks":3});
    let result = run(source, doc);
    assert_eq!(result.status, "PASS", "{result:?}");
    assert_eq!(result.ticks, 2);
    assert_eq!(result.stimulus[0].drive["rst"], "0");
    assert_eq!(result.stimulus[1].drive["rst"], "1");
}

#[test]
fn manual_reset_and_unregistered_data_paths_also_mask_handshakes() {
    let source = "cell Top(clk:in Clock,rst:in Reset,valid:in Bit)->ready:Bit {ready:=1}";
    let mut doc = handshake_plan();
    doc.as_object_mut().unwrap().remove("scoreboards");
    let result = run(source, doc.clone());
    assert_eq!((result.status, result.ticks), ("PASS", 2));
    doc.as_object_mut().unwrap().remove("resets");
    doc["steps"][0]["drive"]["rst"] = json!(1);
    let f = run(source, doc.clone()).failure.unwrap();
    assert_eq!(f.code, "E_TEST_TIMEOUT");
    doc["steps"][0]["drive"]["rst"] = json!("z");
    let f = run(source, doc).failure.unwrap();
    assert_eq!(f.code, "E_TEST_UNKNOWN");
}
