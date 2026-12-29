use super::{URI, inspect, open};
use serde_json::{Value, json};

const WIDE: &str = include_str!("../../../../examples/benchmarks/wide_alu_array.syl");

fn array() -> Value {
    json!({"top":"WideAluArray", "parameters":{"N":"1024"}, "maxPaths":1, "maxDepth":1})
}

#[tokio::test]
async fn every_candidate_and_clock_consumer_matches_the_unpaged_query_in_order() {
    let mut client = open(WIDE).await;
    let mut request_id = 2;
    let mut snapshot = Value::Null;
    for (target, value) in [
        ("position", json!({"line":8,"character":8})),
        ("signal", json!("clk")),
    ] {
        let mut params = array();
        params[target] = value;
        let first = inspect(&mut client, request_id, params.clone()).await;
        let items = |result: &Value| {
            let list = if target == "signal" {
                assert_eq!(result["kind"], "inspection");
                &result["inspection"]["signals"][0]["consumers"]
            } else {
                assert_eq!(result["kind"], "chooseSignal");
                &result["candidates"]
            };
            list.as_array().unwrap().clone()
        };
        let baseline = items(&first["result"]);
        assert_eq!(baseline.len(), 1024);
        assert!(first["result"].get("page").is_none());
        assert!(first["result"]["inspection"].get("page").is_none());
        params["focus"] = json!(true);
        params["pageSize"] = json!(63);
        let mut actual = Vec::new();
        for offset in (0..1024).step_by(63) {
            request_id += 1;
            let next = inspect(&mut client, request_id, params.clone()).await;
            let result = &next["result"];
            let page = if target == "signal" {
                let report = &result["inspection"];
                assert_eq!(report["truncated"], true);
                assert_eq!(report["paths"], first["result"]["inspection"]["paths"]);
                assert_eq!(report["page"]["drivers"], 0);
                assert_eq!(report["page"]["consumers"], 1024);
                &report["page"]
            } else {
                &result["page"]
            };
            if snapshot.is_null() {
                snapshot = page["snapshot"].clone();
                assert!(!snapshot.as_str().unwrap().is_empty());
            }
            assert_eq!(page["snapshot"], snapshot);
            assert_eq!(page["offset"], offset);
            assert_eq!(page["total"], 1024);
            let entries = items(result);
            assert_eq!(entries.len(), 63.min(1024 - offset));
            actual.extend(entries);
            if actual.len() == 1024 {
                assert_eq!(page["next"], Value::Null);
            } else {
                assert!(!page["next"].as_str().unwrap().is_empty());
            }
            params["cursor"] = page["next"].clone();
        }
        assert_eq!(actual, baseline);
        request_id += 1;
    }
}

#[tokio::test]
async fn stale_pages_fail_even_after_refreshing_the_document_version() {
    let mut client = open(WIDE).await;
    let pos = json!({"line":8,"character":8});
    let mut choices = json!({"top":"WideAluArray","position":pos,"focus":true,"pageSize":2});
    let initial = inspect(&mut client, 2, choices.clone()).await;
    choices["cursor"] = initial["result"]["page"]["next"].clone();
    let mut edges = json!({"top":"WideAluArray","signal":"clk","focus":true,"pageSize":2});
    let first = inspect(&mut client, 3, edges.clone()).await;
    edges["cursor"] = first["result"]["inspection"]["page"]["next"].clone();
    assert_ne!(choices["cursor"], edges["cursor"]);
    let mut changed = choices.clone();
    changed["cursor"] = edges["cursor"].clone();
    let mixed = inspect(&mut client, 4, changed).await;
    assert_eq!(mixed["error"]["code"], -32801);
    let mut changed = edges.clone();
    changed["parameters"] = json!({"N":"8"});
    let rebound = inspect(&mut client, 5, changed).await;
    assert_eq!(rebound["error"]["code"], -32801);

    client.send(json!({"jsonrpc":"2.0","method":"textDocument/didChange","params":{
        "textDocument":{"uri":URI,"version":2},"contentChanges":[{"text":format!("{WIDE}\n// changed")}]
    }})).await;
    client.settle().await;
    for (i, mut params) in [choices, edges].into_iter().enumerate() {
        params["textDocument"] = json!({"uri":URI,"version":2});
        let stale = inspect(&mut client, 6 + i as u32 * 2, params.clone()).await;
        assert_eq!(stale["error"]["code"], -32801, "{stale}");
        params.as_object_mut().unwrap().remove("cursor");
        let fresh = inspect(&mut client, 7 + i as u32 * 2, params).await;
        let result = &fresh["result"];
        let page = if result["kind"] == "chooseSignal" {
            &result["page"]
        } else {
            &result["inspection"]["page"]
        };
        assert_eq!(page["offset"], 0);
        assert_ne!(page["snapshot"], initial["result"]["page"]["snapshot"]);
    }
}

#[tokio::test]
async fn a_unique_cursor_hit_pages_the_signal_and_a_miss_remains_a_miss() {
    let mut client = open(WIDE).await;
    let line = WIDE.lines().position(|s| s.contains("words: in")).unwrap();
    let column = WIDE.lines().nth(line).unwrap().find("clk:").unwrap();
    let mut params = json!({"position":{"line":line,"character":column},"top":"WideAluArray","focus":true,"pageSize":3});
    let result = inspect(&mut client, 2, params.clone()).await;
    let signal = &result["result"]["inspection"];
    assert_eq!(signal["selected"], "WideAluArray.clk", "{result}");
    params["cursor"] = signal["page"]["next"].clone();
    let next = inspect(&mut client, 3, params).await;
    assert_eq!(next["result"]["inspection"]["page"]["offset"], 3);
    let miss = inspect(
        &mut client,
        4,
        json!({"position":{"line":0,"character":1},"top":"WideAluArray","focus":true,"pageSize":3}),
    )
    .await;
    assert_eq!(miss["result"], json!({"kind":"noSignal"}));
}

#[tokio::test]
async fn paging_cannot_silently_downgrade_or_ignore_invalid_limits() {
    let mut client = open("cell Top(d: in Bit) -> q: Bit { q := d }").await;
    for (i, params) in [
        json!({"signal":"q","pageSize":1}),
        json!({"signal":"q","focus":true,"cursor":"bogus"}),
        json!({"signal":"q","focus":true,"pageSize":0}),
        json!({"signal":"q","focus":true,"pageSize":257}),
        json!({"signal":"q","focus":true,"pageSize":1,"cursor":"bogus"}),
        json!({"signal":"q","focus":true,"pageSize":1,"cursor":""}),
    ]
    .into_iter()
    .enumerate()
    {
        let reply = inspect(&mut client, i as u32 + 2, params).await;
        assert_eq!(reply["error"]["code"], -32602, "{reply}");
    }
}

#[tokio::test]
async fn editing_a_parent_invalidates_a_child_cursor_even_if_the_child_version_is_current() {
    use crate::protocol_tests::TestClient;
    use std::fs;
    use tower_lsp::lsp_types::Url;

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let child = "cell Gate(d: in Bit) -> q: Bit { q := d }";
    let parent = "use leaf.Gate\ncell Top(x: in Bit) -> y: Bit {
        let a = place Gate(d: x)
        let b = place Gate(d: x)
        y := a and b
    }";
    fs::write(root.join("leaf.syl"), child).unwrap();
    fs::write(root.join("parent.syl"), parent).unwrap();
    let leaf = Url::from_file_path(root.join("leaf.syl")).unwrap();
    let parent_uri = Url::from_file_path(root.join("parent.syl")).unwrap();
    let open = |uri: &Url, text: &str| {
        json!({
            "jsonrpc":"2.0","method":"textDocument/didOpen","params":{
                "textDocument":{"uri":uri,"version":1,"languageId":"syl","text":text}
            }
        })
    };
    let mut client = TestClient::new();
    client
        .initialize(json!({"rootUri":Url::from_directory_path(root).unwrap(),"capabilities":{}}))
        .await;
    client.send(open(&leaf, child)).await;
    client.settle().await;
    let mut params = json!({"textDocument":{"uri":leaf,"version":1},"top":"Top",
        "position":{"line":0,"character":child.find("d:").unwrap()},"focus":true,"pageSize":1});
    let first = inspect(&mut client, 2, params.clone()).await;
    let page = &first["result"]["page"];
    assert_eq!(page["total"], 2, "{first}");
    params["cursor"] = page["next"].clone();
    let valid = inspect(&mut client, 3, params.clone()).await;
    assert_eq!(valid["result"]["candidates"], json!(["Top.b.d"]));
    client
        .send(open(
            &parent_uri,
            &parent.replace("let b", "let c").replace("and b", "and c"),
        ))
        .await;
    client.settle().await;
    let stale = inspect(&mut client, 4, params.clone()).await;
    assert_eq!(stale["error"]["code"], -32801, "{stale}");
    params.as_object_mut().unwrap().remove("cursor");
    let fresh = inspect(&mut client, 5, params.clone()).await;
    assert_ne!(fresh["result"]["page"]["snapshot"], page["snapshot"]);
    params["cursor"] = fresh["result"]["page"]["next"].clone();
    let latest = inspect(&mut client, 6, params).await;
    assert_eq!(latest["result"]["candidates"], json!(["Top.c.d"]));
}
