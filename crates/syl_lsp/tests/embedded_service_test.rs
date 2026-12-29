//! Exercise the public service just as a host with its own transport would.
use serde_json::{Value, json};
use std::future::poll_fn;
use syl_lsp::SylLanguageServer;
use tower_lsp::{LspService, jsonrpc::Request};
use tower_service::Service;

async fn send(service: &mut LspService<SylLanguageServer>, message: Value) -> Value {
    let request: Request = serde_json::from_value(message).unwrap();
    poll_fn(|cx| service.poll_ready(cx)).await.unwrap();
    serde_json::to_value(service.call(request).await.unwrap()).unwrap()
}

async fn initialize(service: &mut LspService<SylLanguageServer>) -> Value {
    let reply = send(
        service,
        json!({
            "jsonrpc":"2.0", "id":1, "method":"initialize", "params":{"capabilities":{}}
        }),
    )
    .await;
    assert!(reply["error"].is_null(), "{reply}");
    send(
        service,
        json!({"jsonrpc":"2.0", "method":"initialized", "params":{}}),
    )
    .await;
    reply["result"]["capabilities"].clone()
}

const URI: &str = "untitled:Untitled-1";

async fn inspect(service: &mut LspService<SylLanguageServer>) -> Value {
    send(
        service,
        json!({
            "jsonrpc":"2.0","id":2,"method":"syl/inspect",
            "params":{"textDocument":{"uri":URI,"version":1},"signal":"Top.q"}
        }),
    )
    .await
}

#[tokio::test]
async fn embedded_service_advertises_and_routes_hardware_requests() {
    let (mut service, _socket) = SylLanguageServer::service(true);
    let capabilities = initialize(&mut service).await;
    assert_eq!(
        capabilities["experimental"]["sylInspect"],
        json!({"method":"syl/inspect","version":1})
    );
    send(
        &mut service,
        json!({
            "jsonrpc":"2.0","method":"textDocument/didOpen",
            "params":{"textDocument":{
                "uri":URI,"languageId":"syl","version":1,
                "text":"cell Top(d: in Bit) -> q: Bit { q := d }"
            }}
        }),
    )
    .await;
    let reply = inspect(&mut service).await;
    assert_eq!(reply["result"]["kind"], "inspection", "{reply}");
    let report = &reply["result"]["inspection"];
    assert_eq!(report["selected"], "Top.q");
    let driver = &report["signals"][0]["drivers"][0];
    assert_eq!(driver["signal"], "Top.d");
    assert_eq!(driver["source"]["uri"], URI);
}

#[tokio::test]
async fn plain_tower_router_does_not_advertise_unregistered_extensions() {
    let (mut service, _socket) = LspService::new(SylLanguageServer::new);
    let capabilities = initialize(&mut service).await;
    assert!(capabilities["experimental"]["sylInspect"].is_null());
    assert!(capabilities["experimental"]["sylInspectFocus"].is_null());
    let reply = inspect(&mut service).await;
    assert_eq!(reply["error"]["code"], -32601, "{reply}");
}
