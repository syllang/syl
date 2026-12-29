use super::*;
use crate::protocol_tests::TestClient;

const URI: &str = "untitled:Untitled-1";

async fn open(text: &str) -> TestClient {
    let mut client = TestClient::new();
    let init = client.initialize(json!({"capabilities":{}})).await;
    assert_eq!(
        init["result"]["capabilities"]["experimental"]["sylInspect"],
        json!({"method":"syl/inspect","version":1})
    );
    client
        .send(
            json!({"jsonrpc":"2.0","method":"textDocument/didOpen","params":{
                "textDocument":{"uri":URI,"version":1,"languageId":"syl","text":text}
            }}),
        )
        .await;
    let fast = client.recv().await;
    assert_eq!(fast["params"]["diagnostics"], json!([]), "{fast}");
    client
}

async fn inspect(client: &mut TestClient, id: u32, mut params: Value) -> Value {
    if params.get("textDocument").is_none() {
        params["textDocument"] = json!({"uri":URI,"version":1});
    }
    client
        .send(json!({
            "jsonrpc":"2.0","id":id,"method":METHOD,"params":params
        }))
        .await;
    loop {
        let reply = client.recv().await;
        if reply["id"] == id {
            return reply;
        }
    }
}

#[tokio::test]
async fn cursor_inspects_utf16_overlay_and_rejects_old_versions() {
    let text = r#"cell Top(clk: in Clock, d: in Bit) -> q: Bit { log("💡") signal data: Bit := d q := data }"#;
    let mut client = open(text).await;
    let cursor = text[..text.rfind("data").unwrap()].encode_utf16().count();
    let at = json!({"position":{"line":0,"character":cursor}});
    let reply = inspect(&mut client, 2, at.clone()).await;
    let data = &reply["result"]["inspection"];
    assert_eq!(reply["result"]["kind"], "inspection", "{reply}");
    assert_eq!(data["schema_version"], 1);
    assert_eq!(data["selected"], "Top.data");
    let signal = &data["signals"][0];
    assert_eq!(signal["width"], 1);
    assert_eq!(signal["drivers"][0]["signal"], "Top.d");
    assert_eq!(signal["consumers"][0]["signal"], "Top.q");
    let location = &signal["consumers"][0]["source"];
    assert_eq!(location["uri"], URI);
    let byte = location["byte_start"].as_u64().unwrap() as usize;
    let utf16 = text[..byte].encode_utf16().count();
    assert!(utf16 < byte);
    assert_eq!(
        location["range"]["start"],
        json!({"line":0,"character":utf16})
    );
    assert!(!data["paths"].as_array().unwrap().is_empty());

    client
        .send(
            json!({"jsonrpc":"2.0","method":"textDocument/didChange","params":{
                "textDocument":{"uri":URI,"version":2},
                "contentChanges":[{"text":"cell Top(x: in Bit) -> y: Bit { y := x }"}]
            }}),
        )
        .await;
    client.settle().await;
    let stale = inspect(&mut client, 3, at).await;
    assert_eq!(stale["error"]["code"], -32801, "{stale}");
    let params = json!({"textDocument":{"uri":URI,"version":2},"signal":"Top.y"});
    let fresh = inspect(&mut client, 4, params).await;
    assert_eq!(
        fresh["result"]["inspection"]["selected"], "Top.y",
        "{fresh}"
    );
}

#[tokio::test]
async fn require_an_explicit_choice_for_roots_and_repeated_instances() {
    let source = "cell Gate(d: in Bit) -> q: Bit { q := d }
                  cell Top(x: in Bit, y: in Bit) -> z: Bit {
                      let left = place Gate(d: x)
                      let right = place Gate(d: y)
                      z := left and right
                  }
                  cell Other(a: in Bit) -> b: Bit { b := a }";
    let mut client = open(source).await;
    let tops = inspect(&mut client, 2, json!({})).await;
    assert_eq!(tops["result"]["kind"], "chooseTop", "{tops}");
    let candidates = tops["result"]["candidates"].as_array().unwrap();
    assert_eq!(candidates.len(), 2);
    let top = candidates
        .iter()
        .filter_map(Value::as_str)
        .find(|name| name.rsplit('.').next() == Some("Top"))
        .unwrap();
    let params = json!({"top":top,"position":{"line":0,"character":source.find("d:").unwrap()}});
    let matches = inspect(&mut client, 3, params).await;
    assert_eq!(matches["result"]["kind"], "chooseSignal", "{matches}");
    let instances = matches["result"]["candidates"].as_array().unwrap();
    assert_eq!(instances.len(), 2);
    assert_ne!(instances[0], instances[1]);
    let params = json!({"top":top,"signal":instances[1]});
    let selected = inspect(&mut client, 4, params).await;
    assert_eq!(selected["result"]["inspection"]["selected"], instances[1]);

    let hierarchy = inspect(&mut client, 5, json!({"top":top})).await;
    let data = &hierarchy["result"]["inspection"];
    assert_eq!(data["hierarchy"].as_array().unwrap().len(), 3);
    assert!(data["selected"].is_null());
    let miss = inspect(
        &mut client,
        6,
        json!({"top":top,"position":{"line":0,"character":0}}),
    )
    .await;
    assert_eq!(miss["result"]["kind"], "noSignal", "{miss}");
}

#[tokio::test]
async fn reject_invalid_hardware_requests_without_guessing() {
    let mut client = open("cell Top(d: in Bit) -> q: Bit { q := d }").await;
    for (index, params) in [
        json!({"signal":"Top.q","position":{"line":0,"character":6}}),
        json!({"position":{"line":0,"character":4294967295_u32}}),
        json!({"top":"Missing"}),
        json!({"signal":"Top.missing"}),
        json!({"signal":"Top.q","maxDepth":0}),
        json!({"signal":"Top.q","maxPaths":1025}),
        json!({"textDocument":{"uri":"untitled:syl/unknown.syl"}}),
        json!({"depth":-1}),
        json!({"parameters":{"W":"18446744073709551616"}}),
        json!({"parameters":{"W":1.5}}),
    ]
    .into_iter()
    .enumerate()
    {
        let reply = inspect(&mut client, 2 + index as u32, params).await;
        assert_eq!(reply["error"]["code"], -32602, "{reply}");
    }
}

#[tokio::test]
async fn protocol_cancel_drops_pending_hardware_request() {
    let mut client = open("cell Top(d: in Bit) -> q: Bit { q := d }").await;
    // Force snapshot acquisition to wait so cancellation is deterministic.
    let host = client.host.clone().lock_owned().await;
    client.scheduler.next_generation(&client.registry);
    client
        .send(json!({"jsonrpc":"2.0","id":2,"method":METHOD,"params":{
            "textDocument":{"uri":URI},"signal":"Top.q"
        }}))
        .await;
    client.settle().await;
    client
        .send(json!({"jsonrpc":"2.0","method":"$/cancelRequest","params":{"id":2}}))
        .await;
    let cancelled = client.recv().await;
    drop(host);
    assert_eq!(cancelled["error"]["code"], -32800, "{cancelled}");
    let fresh = inspect(&mut client, 3, json!({"signal":"Top.q"})).await;
    assert_eq!(fresh["result"]["kind"], "inspection", "{fresh}");
}

#[tokio::test]
async fn an_edit_invalidates_a_hardware_worker_even_if_it_returns_success() {
    let (service, _socket) = SylLanguageServer::service(false);
    let server = service.inner();
    let (ready, started) = tokio::sync::oneshot::channel();
    let (finish, blocked) = std::sync::mpsc::channel();
    let request = server.editor_request(CancellationSlot::Hardware, move |_, _| {
        ready.send(()).unwrap();
        blocked.recv().unwrap();
        Ok(())
    });
    let change = async {
        started.await.unwrap();
        server.next_diagnostics_generation();
        finish.send(()).unwrap();
    };
    let (reply, ()) = tokio::join!(request, change);
    assert_eq!(reply.unwrap_err().code, ErrorCode::RequestCancelled);
}

#[tokio::test]
async fn explicit_top_parameters_determine_the_returned_width() {
    let mut client = open("cell Gate<W: nat>(d: in UInt<W>) -> q: UInt<W> { q := d }").await;
    let params = json!({"top":"Gate","parameters":{"W":"12"},"signal":"Gate.q"});
    let reply = inspect(&mut client, 2, params).await;
    let view = &reply["result"]["inspection"];
    assert_eq!(view["signals"][0]["width"], 12, "{reply}");
    assert_eq!(view["hierarchy"][0]["parameters"]["W"], "12");
}

#[tokio::test]
async fn follow_up_requests_reuse_only_the_matching_successful_specialization() {
    let source = "cell Gate<W: nat>(d: in UInt<W>) -> q: UInt<W> {
                      signal mid: UInt<W> := d
                      q := mid
                  }
                  cell Other(a: in Bit) -> b: Bit { b := a }";
    let mut client = open(source).await;
    let scheduler = Arc::clone(&client.scheduler);
    let snapshot = scheduler
        .snapshot(
            Arc::clone(&client.host),
            scheduler.generation(),
            CancellationToken::new(),
        )
        .await
        .unwrap();
    let published = scheduler.published(&snapshot).unwrap();
    let uri = DocumentUri::new(URI);
    let bindings = Bindings::from([("W".into(), ParamValue::Nat(4))]);
    let gate = |uri: &DocumentUri, token: &CancellationToken| {
        published.index_for(uri, Some("Gate"), &bindings, token)
    };

    let original = gate(&uri, &CancellationToken::new()).unwrap();
    let params = json!({"top":"Gate","parameters":{"W":"4"},"signal":"Gate.q","maxDepth":1});
    let reply = inspect(&mut client, 2, params).await;
    let data = &reply["result"]["inspection"];
    assert_eq!(data["selected"], "Gate.q", "{reply}");
    assert_eq!(data["truncated"], true);
    let params = json!({"top":"Gate","parameters":{"W":"4"},"signal":"Gate.mid"});
    let reply = inspect(&mut client, 3, params).await;
    assert_eq!(reply["result"]["inspection"]["selected"], "Gate.mid");
    assert_eq!(reply["result"]["inspection"]["truncated"], false);

    // A hit must still observe cancellation. Neither a cancellation nor a
    // failed build in another document may evict a usable index.
    let cancelled = CancellationToken::new();
    cancelled.cancel();
    assert_eq!(
        gate(&uri, &cancelled).unwrap_err(),
        HardwareError::Cancelled
    );
    assert!(
        gate(
            &DocumentUri::new("untitled:Missing"),
            &CancellationToken::new()
        )
        .is_err()
    );
    assert!(Arc::ptr_eq(
        &original,
        &gate(&uri, &CancellationToken::new()).unwrap()
    ));

    let params = json!({"top":"Gate","parameters":{"W":"8"},"signal":"Gate.q"});
    let reply = inspect(&mut client, 4, params).await;
    assert_eq!(reply["result"]["inspection"]["signals"][0]["width"], 8);
    // Only one design is retained. Revisit W=4 and require a fresh build.
    let rebuilt = gate(&uri, &CancellationToken::new()).unwrap();
    assert!(!Arc::ptr_eq(&original, &rebuilt));
    let other = inspect(&mut client, 5, json!({"top":"Other","signal":"Other.b"})).await;
    assert_eq!(other["result"]["inspection"]["selected"], "Other.b");
    let ambiguous = inspect(&mut client, 6, json!({})).await;
    assert_eq!(ambiguous["result"]["kind"], "chooseTop");
}

#[tokio::test]
async fn clock_crossing_keeps_its_evidence_and_unknown_latency() {
    let mut client = open(include_str!("../../../../examples/std/cdc.syl")).await;
    let params = json!({"top":"PulseSynchronizer","signal":"synced.sync_out"});
    let reply = inspect(&mut client, 2, params).await;
    let view = &reply["result"]["inspection"];
    assert_eq!(
        view["signals"][0]["latency"],
        json!({"cycles":null,"reason":"clock_crossing"}),
        "{reply}"
    );
    let edges = view["cdc_edges"].as_array().unwrap();
    let crossing = edges
        .iter()
        .find(|edge| edge["kind"] == "two_flop_sync")
        .unwrap();
    assert_eq!(crossing["evidence"], "checked_source");
    assert_eq!(crossing["source_clock"], "PulseSynchronizer.src_clk");
    assert_eq!(crossing["destination_clock"], "PulseSynchronizer.dst_clk");
}

#[tokio::test]
async fn invalid_overlay_cannot_fall_back_to_the_last_valid_design() {
    let mut client = open("cell Top(x: in Bit) -> y: Bit { y := x }").await;
    let initial = inspect(&mut client, 2, json!({})).await;
    assert_eq!(initial["result"]["kind"], "inspection");
    client
        .send(
            json!({"jsonrpc":"2.0","method":"textDocument/didChange","params":{
                "textDocument":{"uri":URI,"version":2},"contentChanges":[{"text":"cell Top("}]
            }}),
        )
        .await;
    client.settle().await;
    let invalid = inspect(
        &mut client,
        3,
        json!({"textDocument":{"uri":URI,"version":2}}),
    )
    .await;
    assert_eq!(invalid["error"]["code"], -32803, "{invalid}");
}

#[tokio::test]
async fn hardware_waits_for_a_successful_workspace_reload_even_across_overlay_edits() {
    use std::fs;
    use tower_lsp::lsp_types::Url;

    async fn diagnostics(client: &mut TestClient, uri: &Url, version: Option<i32>) -> Value {
        loop {
            let mut message = client.recv().await;
            let params = &mut message["params"];
            if params["uri"] == uri.as_str() && params["version"] == json!(version) {
                return params["diagnostics"].take();
            }
        }
    }

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let config = "[paths]\nworkspace_roots=['.']\n";
    let text = "cell Top(d: in Bit) -> q: Bit { q := d }";
    fs::write(root.join("syl.toml"), config).unwrap();
    fs::write(root.join("top.syl"), text).unwrap();
    let uri = Url::from_file_path(root.join("top.syl")).unwrap();
    let manifest = Url::from_file_path(root.join("syl.toml")).unwrap();
    let reload = json!({"jsonrpc":"2.0","method":"workspace/didChangeWatchedFiles",
        "params":{"changes":[{"uri":manifest,"type":2}]}
    });
    let query = |version, signal: &str| json!({"textDocument":{"uri":uri,"version":version}, "top":"Top","signal":signal});
    let mut client = TestClient::new();
    let root_uri = Url::from_directory_path(&root).unwrap();
    client
        .initialize(json!({"rootUri":root_uri,"capabilities":{}}))
        .await;
    client
        .send(
            json!({"jsonrpc":"2.0","method":"textDocument/didOpen","params":{
                "textDocument":{"uri":uri,"version":1,"languageId":"syl","text":text}
            }}),
        )
        .await;
    assert_eq!(diagnostics(&mut client, &uri, Some(1)).await, json!([]));
    let initial = inspect(&mut client, 2, query(1, "Top.q")).await;
    assert_eq!(initial["result"]["kind"], "inspection", "{initial}");

    fs::write(root.join("syl.toml"), "[broken").unwrap();
    client.send(reload.clone()).await;
    let issue = diagnostics(&mut client, &manifest, None).await;
    assert_eq!(issue[0]["code"], "E_PROJECT", "{issue}");
    let failed = inspect(&mut client, 3, query(1, "Top.q")).await;
    assert_eq!(failed["error"]["code"], -32803, "{failed}");
    assert_eq!(failed["error"]["message"], issue[0]["message"]);

    let edited = "cell Top(d: in Bit) -> q: Bit { signal stage: Bit := d q := stage }";
    client
        .send(
            json!({"jsonrpc":"2.0","method":"textDocument/didChange","params":{
                "textDocument":{"uri":uri,"version":2},"contentChanges":[{"text":edited}]
            }}),
        )
        .await;
    assert_eq!(diagnostics(&mut client, &uri, Some(2)).await, json!([]));
    let blocked = inspect(&mut client, 4, query(2, "Top.stage")).await;
    assert_eq!(blocked["error"], failed["error"]);

    fs::write(root.join("syl.toml"), config).unwrap();
    client.send(reload).await;
    assert_eq!(diagnostics(&mut client, &manifest, None).await, json!([]));
    let latest = inspect(&mut client, 5, query(2, "Top.stage")).await;
    assert_eq!(
        latest["result"]["inspection"]["selected"], "Top.stage",
        "{latest}"
    );
    let old = inspect(&mut client, 6, query(1, "Top.q")).await;
    assert_eq!(old["error"]["code"], -32801, "{old}");
}

#[tokio::test]
async fn explicit_top_follows_imports_from_the_child_overlay() {
    use std::fs;
    use tower_lsp::lsp_types::Url;

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let leaf = root.join("leaf.syl");
    fs::write(&leaf, "cell Gate(d: in Bit) -> q: Bit { q := d }").unwrap();
    let parent = "use leaf.Gate\ncell Top(x: in Bit) -> y: Bit {
        let child = place Gate(d: x) y := child
    }";
    for file in ["app.syl", "other.syl"] {
        fs::write(root.join(file), parent).unwrap();
    }
    fs::write(root.join("broken.syl"), "cell Broken(").unwrap();
    let root_uri = Url::from_directory_path(root).unwrap();
    let uri = Url::from_file_path(leaf).unwrap();
    let text = "cell Gate(d: in Bit) -> q: Bit { signal data: Bit := d q := data }";
    let mut client = TestClient::new();
    client
        .initialize(json!({"rootUri":root_uri,"capabilities":{}}))
        .await;
    client
        .send(
            json!({"jsonrpc":"2.0","method":"textDocument/didOpen","params":{
                "textDocument":{"uri":uri,"version":1,"languageId":"syl","text":text}
            }}),
        )
        .await;
    client.settle().await;
    let mut params = json!({
        "textDocument":{"uri":uri,"version":1}, "top":"Top",
        "position":{"line":0,"character":text.rfind("data").unwrap()}
    });
    let ambiguous = inspect(&mut client, 2, params.clone()).await;
    assert_eq!(
        ambiguous["result"],
        json!({
            "kind":"chooseTop","candidates":["app.Top","other.Top"]
        }),
        "{ambiguous}"
    );
    params["top"] = json!("app.Top");
    let response = inspect(&mut client, 3, params).await;
    let data = &response["result"]["inspection"];
    assert_eq!(data["top"], "app.Top", "{response}");
    assert_eq!(data["selected"], "app.Top.child.data", "{response}");
    assert_eq!(data["signals"][0]["source"]["uri"], json!(uri));
}

#[path = "focus_tests.rs"]
mod focus_tests;

#[path = "pages_tests.rs"]
mod pages_tests;
