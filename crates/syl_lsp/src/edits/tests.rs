use super::{CODE, PREVIEW};
use crate::{cancellation::CancellationSlot, protocol_tests::TestClient};
use serde_json::{Value, json};
use std::fs;
use tower_lsp::lsp_types::Url;

const SOURCE: &str =
    "// 🔌 → é\r\ncell Top(x: in Bit, y: out Bit) {\r\n\ty := not x\r\n\ty := not x\r\n}\r\n";

async fn actions(
    client: &mut TestClient,
    id: u32,
    uri: &str,
    diagnostic: &Value,
    kind: &str,
) -> Value {
    client
        .send(json!({
            "jsonrpc":"2.0", "id":id, "method":"textDocument/codeAction",
            "params":{
                "textDocument":{"uri":uri}, "range":diagnostic["range"],
                "context":{"diagnostics":[diagnostic],"only":[kind]}
            }
        }))
        .await;
    loop {
        let response = client.recv().await;
        if response["id"] == id {
            assert!(response.get("error").is_none(), "{response}");
            return response["result"].clone();
        }
    }
}

#[tokio::test]
async fn only_opted_in_clients_get_the_preview_command() {
    for options in [Value::Null, json!({"syl":{"verifiedEdits":2}})] {
        let mut client = TestClient::new();
        let reply = client
            .initialize(json!({
                "capabilities":{}, "initializationOptions":options,
            }))
            .await;
        assert!(
            reply["result"]["capabilities"]
                .get("codeActionProvider")
                .is_none()
        );
    }
}

#[tokio::test]
async fn published_error_produces_a_versioned_preview_and_never_a_workspace_edit() {
    let temp = tempfile::Builder::new()
        .prefix("syl café ")
        .tempdir()
        .unwrap();
    let root = temp.path().canonicalize().unwrap();
    let path = root.join("top.syl");
    let disk = "cell Top(x: in Bit, y: out Bit) { y := x }\n";
    fs::write(&path, disk).unwrap();
    let uri = Url::from_file_path(&path).unwrap().to_string();
    let mut client = TestClient::new();
    let reply = client
        .initialize(json!({
            "rootUri": Url::from_file_path(root).unwrap(),
            "capabilities": {}, "initializationOptions":{"syl":{"verifiedEdits":1}}
        }))
        .await;
    assert_eq!(
        reply["result"]["capabilities"]["codeActionProvider"]["codeActionKinds"],
        json!(["quickfix"])
    );
    client
        .send(json!({
            "jsonrpc":"2.0","method":"textDocument/didOpen",
            "params":{"textDocument":{"uri":uri,"version":42,"languageId":"syl","text":SOURCE}}
        }))
        .await;
    let diagnostic = loop {
        let message = client.recv().await;
        let params = &message["params"];
        if params["version"] == 42 && params["diagnostics"][0]["code"] == CODE {
            assert_eq!(params["uri"], uri);
            break params["diagnostics"][0].clone();
        }
    };
    let result = actions(&mut client, 2, &uri, &diagnostic, "quickfix").await;
    assert_eq!(result.as_array().unwrap().len(), 1, "{result}");
    let action = &result[0];
    assert_eq!(action["kind"], "quickfix");
    assert_eq!(action["diagnostics"][0], diagnostic);
    assert!(action.get("edit").is_none());
    assert!(action.get("isPreferred").is_none());
    assert_eq!(action["command"]["command"], PREVIEW);
    let edit = &action["command"]["arguments"][0];
    assert_eq!(edit["document_version"], 42);
    assert_eq!(edit["uri"], uri);
    assert_eq!(edit["primary"]["range"], diagnostic["range"]);
    assert_eq!(edit["remove"]["byte_start"], SOURCE.rfind("\ty").unwrap());
    assert_eq!(edit["expected_text"], "\ty := not x\r\n");
    for hash in ["source_sha256", "edited_sha256", "workspace_sha256"] {
        assert_eq!(edit[hash].as_str().unwrap().len(), 64);
    }
    assert_eq!(
        actions(&mut client, 3, &uri, &diagnostic, "source.fixAll").await,
        json!([])
    );
    let mut stale = diagnostic.clone();
    stale["range"]["start"]["line"] = json!(0);
    assert_eq!(
        actions(&mut client, 4, &uri, &stale, "quickfix").await,
        json!([])
    );
    let token = client.registry.replace(CancellationSlot::Edits);
    client
        .send(json!({
            "jsonrpc":"2.0","method":"textDocument/didChange","params":{
                "textDocument":{"uri":uri,"version":43}, "contentChanges":[{"text":disk}]
            }
        }))
        .await;
    while client.recv().await["params"]["version"] != 43 {}
    assert!(token.is_cancelled());
    assert_eq!(
        actions(&mut client, 5, &uri, &diagnostic, "quickfix").await,
        json!([])
    );
    assert_eq!(fs::read_to_string(path).unwrap(), disk);
}
