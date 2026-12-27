use super::*;

fn relative_params(tree: &Tree) -> serde_json::Value {
    json!({
        "rootUri":tree.uri("app [#]/src"),
        "capabilities":{"workspace":{"didChangeWatchedFiles":{
            "dynamicRegistration":true, "relativePatternSupport":true
        }}}
    })
}

#[test]
fn relative_watches_scope_parent_files_and_external_dependencies_to_their_own_directories() {
    let tree = Tree::new();
    let path = tree.write(
        "app [#]/syl.toml",
        "schema_version=1\n[dependencies]\nchip={path='../{chip}'}\n[paths]\nopaque_summaries=['meta/x.json']\n",
    );
    tree.write("app [#]/src/main.syl", "cell Main() {}\n");
    tree.write("app [#]/meta/x.json", summary());
    tree.write(
        "{chip}/syl.toml",
        "schema_version=1\n[project]\nname='chip'\nversion='1.0.0'\n[ip]\nfiles=['rtl files/shim[1].bin']\n",
    );
    tree.write("{chip}/rtl files/shim[1].bin", "description");
    ProjectManifest::update_lockfile(&path).unwrap();
    let params = serde_json::from_value(relative_params(&tree)).unwrap();
    let mut workspace = WorkspaceState::new(&params);
    workspace.configure_host(&mut AnalysisHost::new()).unwrap();
    let registration = workspace.registration().register_options.unwrap();
    let patterns = registration["watchers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|w| w["globPattern"].clone())
        .collect::<Vec<_>>();
    let expected = [
        ("app [#]", "syl.toml"),
        ("app [#]", "syl.lock"),
        ("app [#]/meta", "x.json"),
        ("{chip}", "syl.toml"),
        ("{chip}", "**/*.syl"),
        ("{chip}/rtl files", "shim[[]1[]].bin"),
    ];
    assert_eq!(
        patterns.iter().filter(|p| p.is_object()).count(),
        expected.len()
    );
    for (base, pattern) in expected {
        let target = json!({"baseUri":tree.uri(base), "pattern":pattern});
        assert!(
            patterns.contains(&target),
            "{target} missing from {patterns:?}"
        );
    }
}

#[tokio::test(start_paused = true)]
async fn stale_lock_at_startup_recovers_after_only_the_external_ip_is_restored() {
    let tree = Tree::new();
    let path = tree.write(
        "app [#]/syl.toml",
        "schema_version=1\n[paths]\nworkspace_roots=['src']\n[dependencies]\nchip={path='../chip'}\n",
    );
    tree.write(
        "app [#]/src/main.syl",
        "use chip.wire.Flag\ncell Main(d: in Flag) {}\n",
    );
    tree.write(
        "chip/syl.toml",
        "schema_version=1\n[project]\nname='chip'\nversion='1.0.0'\n[ip]\nfiles=['rtl/shim.bin']\n",
    );
    tree.write("chip/wire.syl", "bundle Flag { data: Bit }\n");
    let ip = tree.write("chip/rtl/shim.bin", "original");
    ProjectManifest::update_lockfile(&path).unwrap();
    fs::write(&ip, [0xff]).unwrap();

    let mut client = TestClient::new();
    client.initialize(relative_params(&tree)).await;
    let registration = client.recv().await;
    let watchers = registration["params"]["registrations"][0]["registerOptions"]["watchers"]
        .as_array()
        .unwrap();
    for (base, pattern) in [("chip/rtl", "shim.bin"), ("chip", "**/*.syl")] {
        let target = json!({"baseUri":tree.uri(base), "pattern":pattern});
        assert!(
            watchers.iter().any(|w| w["globPattern"] == target),
            "{target} missing"
        );
    }
    client
        .send(json!({"jsonrpc":"2.0","id":registration["id"],"result":null}))
        .await;
    let error = client.recv().await;
    let manifest = tree.uri("app [#]/syl.toml");
    assert_eq!(error["params"]["uri"], manifest.as_str());
    assert_eq!(
        error["params"]["diagnostics"][0]["code"],
        "E_DEPENDENCY_LOCK"
    );

    fs::write(ip, "original").unwrap();
    client
        .send(
            json!({"jsonrpc":"2.0","method":"workspace/didChangeWatchedFiles",
                "params":{"changes":[{"uri":tree.uri("chip/rtl/shim.bin"),"type":2}]}
            }),
        )
        .await;
    client.settle().await;
    tokio::time::advance(std::time::Duration::from_millis(150)).await;
    loop {
        let notification = client.recv().await;
        assert_eq!(notification["method"], "textDocument/publishDiagnostics");
        assert_eq!(
            notification["params"]["diagnostics"],
            json!([]),
            "{notification}"
        );
        if notification["params"]["uri"] == manifest.as_str() {
            break;
        }
    }
    client
        .send(
            json!({"jsonrpc":"2.0","id":2,"method":"textDocument/definition","params":{
                "textDocument":{"uri":tree.uri("app [#]/src/main.syl")},
                "position":{"line":0,"character":16}
            }}),
        )
        .await;
    loop {
        let response = client.recv().await;
        if response["id"] == 2 {
            assert_eq!(
                response["result"]["uri"],
                tree.uri("chip/wire.syl").as_str(),
                "{response}"
            );
            break;
        }
    }
}
