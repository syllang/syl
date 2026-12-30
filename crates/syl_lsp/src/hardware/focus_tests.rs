use super::{URI, inspect, open};
use crate::protocol_tests::TestClient;
use serde_json::json;

const WIDE: &str = include_str!("../../../../examples/benchmarks/wide_alu_array.syl");

#[tokio::test]
async fn opt_in_focus_preserves_version_one_and_rejects_missing_selectors() {
    let mut client = TestClient::new();
    let init = client.initialize(json!({"capabilities":{}})).await;
    let extensions = &init["result"]["capabilities"]["experimental"];
    assert_eq!(
        extensions["sylInspect"],
        json!({"method":"syl/inspect","version":1})
    );
    assert_eq!(extensions["sylInspectFocus"]["version"], 2);
    assert_eq!(extensions["sylInspectFocus"]["method"], "syl/inspect");
    assert_eq!(extensions["sylInspectFocus"]["maxPageSize"], 256);
    let reply = inspect(&mut client, 2, json!({"focus":true})).await;
    assert_eq!(reply["error"]["code"], -32602, "{reply}");
}

#[tokio::test]
async fn selecting_one_instance_of_a_large_array_avoids_serializing_its_siblings() {
    let mut client = open(WIDE).await;
    let mut sizes = Vec::new();
    for n in [4, 1024] {
        let mut args =
            json!({"top":"WideAluArray","parameters":{"N":n.to_string()},"signal":"lanes[3].acc"});
        let original = inspect(&mut client, n, args.clone()).await;
        let old = &original["result"]["inspection"];
        assert_eq!(old["schema_version"], 1);
        assert_eq!(old["hierarchy"].as_array().unwrap().len(), n as usize + 1);
        args["focus"] = json!(true);
        let response = inspect(&mut client, n + 1, args).await;
        let bytes = serde_json::to_vec(&response).unwrap().len();
        assert!(bytes <= 16 * 1024, "{bytes} bytes");
        sizes.push(bytes);
        assert_eq!(response["result"]["kind"], "inspection", "{response}");
        let new = &response["result"]["inspection"];
        assert_eq!(new["schema_version"], 2);
        assert_eq!(new["hierarchy_total"], n + 1);
        assert_eq!(new["hierarchy"].as_array().unwrap().len(), 2);
        assert_eq!(new["hierarchy"][1]["id"], "WideAluArray.lanes[3]");
        for key in [
            "top",
            "selected",
            "signals",
            "paths",
            "truncated",
            "cdc_edges",
        ] {
            assert_eq!(new[key], old[key], "{key}");
        }
    }
    assert!(sizes[1].abs_diff(sizes[0]) < 1024, "{sizes:?}");
}

#[tokio::test]
async fn focused_cursor_requests_observe_utf16_overlays_and_explicit_choices() {
    let text = r#"cell Top(clk: in Clock, d: in Bit) -> q: Bit { log("💡") signal data: Bit := d q := data }"#;
    let mut client = open(text).await;
    let col = text[..text.rfind("data").unwrap()].encode_utf16().count();
    let at = json!({"position":{"line":0,"character":col}});
    let full = inspect(&mut client, 2, at.clone()).await;
    let mut args = at;
    args["focus"] = json!(true);
    let focus = inspect(&mut client, 3, args.clone()).await;
    let result = &focus["result"]["inspection"];
    assert_eq!(result["schema_version"], 2);
    assert_eq!(result["signals"], full["result"]["inspection"]["signals"]);
    assert_eq!(result["selected"], "Top.data");
    assert_eq!(result["signals"][0]["source"]["uri"], URI);
    args["textDocument"] = json!({"uri":URI,"version":0});
    let stale = inspect(&mut client, 4, args).await;
    assert_eq!(stale["error"]["code"], -32801);

    let mut instances = open(WIDE).await;
    let candidates = inspect(
        &mut instances,
        2,
        json!({
            "focus":true,"top":"WideAluArray","position":{"line":8,"character":8}
        }),
    )
    .await;
    assert_eq!(candidates["result"]["kind"], "chooseSignal");
    assert_eq!(
        candidates["result"]["candidates"].as_array().unwrap().len(),
        4
    );
    let miss = inspect(
        &mut instances,
        3,
        json!({
            "focus":true,"top":"WideAluArray","position":{"line":0,"character":1}
        }),
    )
    .await;
    assert_eq!(miss["result"]["kind"], "noSignal");
}

#[tokio::test]
async fn saved_instance_pins_effective_width_and_unsaved_sources() {
    use syl_session::instance::{Instance, InstanceMode, parse_parameters};

    let text = "cell Top<W: nat = 4>(d: in UInt<W>) -> q: UInt<W> { q := d }";
    let mut client = open(text).await;
    let snapshot = client.host.lock().await.snapshot().unwrap();
    let saved = Instance::resolve(
        &snapshot,
        None,
        "Top",
        &parse_parameters(&["W=7".into()]).unwrap(),
        InstanceMode::Concrete,
    )
    .unwrap();
    let mut args = json!({"instance":saved,"signal":"q","focus":true});
    let response = inspect(&mut client, 2, args.clone()).await;
    let report = &response["result"]["inspection"];
    assert_eq!(report["signals"][0]["width"], 7, "{response}");

    let mut conflict = args.clone();
    conflict["top"] = json!("Top");
    let reply = inspect(&mut client, 3, conflict).await;
    assert_eq!(reply["error"]["code"], -32602, "{reply}");
    let mut malformed = args.clone();
    malformed["instance"]["debug"] = json!("extension");
    let reply = inspect(&mut client, 4, malformed).await;
    assert_eq!(reply["error"]["code"], -32602, "{reply}");

    client
        .send(
            json!({"jsonrpc":"2.0","method":"textDocument/didChange","params":{
                "textDocument":{"uri":URI,"version":2},
                "contentChanges":[{"text":format!("{text}\n// moved")}]
            }}),
        )
        .await;
    client.settle().await;
    args["textDocument"] = json!({"uri":URI,"version":2});
    let stale = inspect(&mut client, 5, args).await;
    assert_eq!(stale["error"]["code"], -32801, "{stale}");
}
