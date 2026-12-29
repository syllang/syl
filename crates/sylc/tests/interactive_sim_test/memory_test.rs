use super::run;
use serde_json::json;

#[test]
fn inspect_fifo_after_a_write_without_clocks_or_implicit_settle() {
    let r = run(
        include_str!("../../../../examples/std/fifo.syl"),
        "SyncFifo",
        &["--param", "T_WIDTH=8", "--param", "DEPTH=4"],
        r#"{"op":"memory","path":"storage","address":0}
{"op":"step","drive":{"rst":"1","push":"0","pop":"0"},"clocks":["clk"]}
{"op":"step","drive":{"rst":"0","push":"1","wdata":"10001"},"clocks":["clk"]}
{"op":"memory","path":"storage","address":0,"count":4}
{"op":"memory","path":"SyncFifo.storage","address":3}
{"op":"peek","read":["count","rdata"]}
{"op":"step","drive":{"wdata":"x10z0101"},"clocks":["clk"]}
{"op":"memory","path":"dut_test.SyncFifo.storage","address":0,"count":2}"#,
        true,
    );
    assert_eq!(r.len(), 9);
    assert_eq!(r[1]["error"]["code"], "invalid");
    assert_eq!(r[1]["step"], 0);
    assert_eq!(
        r[4],
        json!({"ok":true,"path":"SyncFifo.storage","canonical_path":"dut_test.SyncFifo.storage","width":8,"depth":4,
        "address":0,"words":["00010001","xxxxxxxx","xxxxxxxx","xxxxxxxx"],"cycle":2,"step":2})
    );
    assert_eq!(r[5]["words"], json!(["xxxxxxxx"]));
    assert_eq!(r[5]["address"], 3);
    assert_eq!(
        r[6],
        json!({"ok":true,"values":{"count":"001","rdata":"00010001"},"step":2,"cycle":2})
    );
    assert_eq!(r[8]["words"], json!(["00010001", "x10z0101"]));
    assert_eq!(r[8]["cycle"], 3);
    for reply in [&r[4], &r[5], &r[8]] {
        assert_eq!(reply["path"], "SyncFifo.storage");
        assert_eq!(reply["canonical_path"], "dut_test.SyncFifo.storage");
    }
}

#[test]
fn validate_the_entire_window_before_touching_a_nested_memory() {
    let source = "cell Leaf()->q:UInt<8> { mem bank:[2] UInt<8>=[23,17] q:=mem_read_comb(bank,0) }
                  cell Top()->q:UInt<8> { let nested=place Leaf() q:=nested }";
    let r = run(
        source,
        "Top",
        &[],
        r#"{"op":"step"}
{"op":"memory","path":"bank","address":0}
{"op":"memory","path":"nested.q","address":0}
{"op":"memory","path":"nested.bank"}
{"op":"memory","path":"nested.bank","address":0,"count":0}
{"op":"memory","path":"nested.bank","address":-1}
{"op":"memory","path":"nested.bank","address":2}
{"op":"memory","path":"nested.bank","address":1,"count":2}
{"op":"memory","path":"nested.bank","address":4294967295,"count":1}
{"op":"memory","path":"nested.bank","address":0,"count":1.5}
{"op":"memory","path":"nested.bank","address":0,"write":"1"}
{"op":"memory","path":"nested.bank","address":0,"address":1}
{"op":"memory","path":"nested.bank","address":0,"count":2}"#,
        true,
    );
    assert_eq!(r.len(), 14);
    for invalid in &r[2..13] {
        assert_eq!(invalid["error"]["code"], "invalid", "{invalid}");
        assert_eq!(invalid["step"], 1);
        assert_eq!(invalid["cycle"], 0);
        assert_eq!(invalid["terminal"], false);
    }
    assert_eq!(r[13]["words"], json!(["00010111", "00010001"]));
    assert_eq!(r[13]["step"], 1);
}

#[test]
fn memory_limits_cover_words_and_total_binary_characters() {
    let source = "cell Top()->q:UInt<32769> {
        mem wide:[256] UInt<32769>
        mem narrow:[300] Bit
        q:=mem_read_comb(wide,0)
    }";
    let r = run(
        source,
        "Top",
        &[],
        r#"{"op":"step"}
{"op":"memory","path":"narrow","address":0,"count":257}
{"op":"memory","path":"wide","address":0,"count":256}
{"op":"memory","path":"narrow","address":44,"count":256}"#,
        true,
    );
    assert_eq!(r[2]["error"]["code"], "invalid");
    assert_eq!(r[3]["error"]["code"], "invalid");
    assert_eq!(r[4]["words"].as_array().unwrap().len(), 256);
    assert_eq!(r[4]["step"], 1);
}

#[test]
fn memory_replies_preserve_both_the_selected_and_canonical_hierarchy() {
    let source = "cell Leaf()->q:UInt<8> { mem bank:[1] UInt<8>=[23] q:=mem_read_comb(bank,0) }
                  cell Top()->q:UInt<8> { let nested=place Leaf() q:=nested }";
    for top in ["Top", "dut_test.Top"] {
        let r = run(
            source,
            top,
            &[],
            r#"{"op":"step"}
{"op":"memory","path":"nested.bank","address":0}
{"op":"memory","path":"dut_test.Top.nested.bank","address":0}
{"op":"memory","path":"other.Top.nested.bank","address":0}"#,
            true,
        );
        assert_eq!(r[2], r[3]);
        assert_eq!(r[2]["path"], format!("{top}.nested.bank"));
        assert_eq!(r[2]["canonical_path"], "dut_test.Top.nested.bank");
        assert_eq!(r[2]["words"], json!(["00010111"]));
        assert_eq!(r[4]["error"]["code"], "invalid");
    }
}
