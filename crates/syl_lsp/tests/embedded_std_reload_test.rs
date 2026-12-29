//! Run the actual stdio server outside the checkout so it must use the
//! bundled sources, even when Cargo built it under a repository with std.
use same_file::Handle;
use serde_json::{Value, json};
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    path::Path,
    process::{Child, Command, Stdio},
    sync::mpsc::{self, Receiver},
    time::Duration,
};
use tower_lsp::lsp_types::Url;

struct Server {
    process: Child,
    messages: Receiver<Value>,
}

impl Server {
    fn start(root: &Path) -> Self {
        let binary = Path::new(env!("CARGO_BIN_EXE_syl_lsp"));
        let isolated = root.join(binary.file_name().unwrap());
        if fs::hard_link(binary, &isolated).is_err() {
            fs::copy(binary, &isolated).unwrap();
        }
        let mut process = Command::new(isolated)
            .current_dir(root)
            .env_remove("SYL_STD_ROOT")
            .env("TMPDIR", root)
            .env("TMP", root)
            .env("TEMP", root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut input = BufReader::new(process.stdout.take().unwrap());
        let (tx, messages) = mpsc::channel();
        std::thread::spawn(move || {
            loop {
                let mut size = None;
                let mut header = String::new();
                loop {
                    header.clear();
                    if input.read_line(&mut header).unwrap() == 0 {
                        return;
                    }
                    if header == "\r\n" {
                        break;
                    }
                    if let Some(n) = header.strip_prefix("Content-Length:") {
                        size = Some(n.trim().parse::<usize>().unwrap());
                    }
                }
                let mut bytes = vec![0; size.unwrap()];
                input.read_exact(&mut bytes).unwrap();
                if tx.send(serde_json::from_slice(&bytes).unwrap()).is_err() {
                    return;
                }
            }
        });
        Self { process, messages }
    }

    fn send(&mut self, message: Value) {
        let body = message.to_string();
        let input = self.process.stdin.as_mut().unwrap();
        write!(input, "Content-Length: {}\r\n\r\n{body}", body.len()).unwrap();
        input.flush().unwrap();
    }

    fn until(&self, accept: impl Fn(&Value) -> bool) -> Value {
        loop {
            let message = self.messages.recv_timeout(Duration::from_secs(10)).unwrap();
            if accept(&message) {
                return message;
            }
        }
    }

    fn request(&mut self, id: u32, method: &str, params: &Value) -> Value {
        self.send(json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}));
        let reply = self.until(|msg| msg["id"] == id);
        assert!(reply.get("error").is_none(), "{reply}");
        reply["result"].clone()
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

#[test]
fn help_describes_the_stdio_server_and_standard_library_option() {
    for flag in ["--help", "-h"] {
        let output = Command::new(env!("CARGO_BIN_EXE_syl_lsp"))
            .arg(flag)
            .output()
            .unwrap();
        assert!(output.status.success());
        assert!(output.stderr.is_empty());
        let help = String::from_utf8(output.stdout).unwrap();
        for expected in ["Usage: syl_lsp", "--stdio", "--no-std", "--version"] {
            assert!(help.contains(expected), "{help}");
        }
    }
}

#[test]
fn version_exits_without_starting_the_stdio_server() {
    for flag in ["--version", "-V"] {
        let output = Command::new(env!("CARGO_BIN_EXE_syl_lsp"))
            .arg(flag)
            .output()
            .unwrap();
        assert!(output.status.success());
        assert_eq!(
            output.stdout,
            concat!("syl_lsp ", env!("CARGO_PKG_VERSION"), "\n").as_bytes()
        );
        assert!(output.stderr.is_empty());
    }
}

#[test]
fn open_embedded_declaration_stays_connected_across_manifest_reload() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let uri = |path: &str| Url::from_file_path(root.join(path)).unwrap();
    let manifest = "[paths]\nworkspace_roots=['src']\n";
    let line = "cell Top(s: in Stream<Word>.tap) { let v = s.valid }";
    let text = format!("use std.stream.Stream\nbundle Word {{ data: Bit }}\n{line}\n");
    fs::create_dir(root.join("src")).unwrap();
    fs::write(root.join("src/main.syl"), &text).unwrap();
    fs::write(root.join("syl.toml"), manifest).unwrap();

    let mut server = Server::start(&root);
    let init = server.request(
        1,
        "initialize",
        &json!({"rootUri":uri(""),"capabilities":{}}),
    );
    assert_eq!(
        init["serverInfo"],
        json!({"name": "syl_lsp", "version": env!("CARGO_PKG_VERSION")})
    );
    server.send(json!({"jsonrpc":"2.0","method":"initialized","params":{}}));
    let main = uri("src/main.syl");
    let usage = json!({"textDocument":{"uri":main},"position":{"line":2,"character":line.find("valid").unwrap()}});
    let definition = server.request(2, "textDocument/definition", &usage);
    let embedded = Url::parse(definition["uri"].as_str().unwrap()).unwrap();
    let path = embedded.to_file_path().unwrap();
    assert!(path.starts_with(&root), "not the embedded copy: {path:?}");
    let original = Handle::from_path(&path).unwrap();
    let source = fs::read_to_string(&path).unwrap();
    server.send(json!({"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{"uri":embedded,"languageId":"syl","version":1,"text":source}}}));
    server.until(|m| m["params"]["uri"] == embedded.as_str() && m["params"]["version"] == 1);
    let decl = json!({"textDocument":{"uri":embedded},"position":definition["range"]["start"],"context":{"includeDeclaration":true}});
    let refs = server.request(3, "textDocument/references", &decl);
    assert!(
        refs.as_array()
            .unwrap()
            .iter()
            .any(|r| r["uri"] == main.as_str()),
        "{refs}"
    );

    // Wait for a new document to be discovered by each manifest reload.
    // Unchanged documents do not receive a fresh diagnostic publication.
    let reload = |server: &mut Server, settings: &str, probe: &str| {
        let file = format!("src/{probe}.syl");
        fs::write(root.join(&file), format!("cell {probe}() {{}}")).unwrap();
        fs::write(root.join("syl.toml"), format!("{manifest}{settings}\n")).unwrap();
        server.send(json!({
            "jsonrpc":"2.0", "method":"workspace/didChangeWatchedFiles",
            "params":{"changes":[{"uri":uri("syl.toml"),"type":2}]}
        }));
        server.until(|m| m["params"]["uri"] == uri(&file).as_str());
    };
    reload(&mut server, "# reload", "Probe");
    assert_eq!(
        server.request(4, "textDocument/definition", &usage),
        definition
    );
    assert_eq!(fs::read_to_string(&path).unwrap(), source);
    assert_eq!(Handle::from_path(&path).unwrap(), original);
    assert_eq!(server.request(5, "textDocument/references", &decl), refs);
    let rename = json!({"textDocument":decl["textDocument"],"position":decl["position"],"newName":"valid_flag"});
    let edits = server.request(6, "textDocument/rename", &rename);
    for file in [&embedded, &main] {
        assert!(
            edits["changes"][file.as_str()]
                .as_array()
                .is_some_and(|changes| !changes.is_empty()),
            "{edits}"
        );
    }

    // Selecting an explicit root must redirect lookups without deleting the
    // open embedded document. Restoring defaults reconnects that exact file.
    fs::create_dir(root.join("custom")).unwrap();
    fs::write(root.join("custom/stream.syl"), source).unwrap();
    reload(&mut server, "std_roots=['custom']", "Switched");
    assert_eq!(
        server.request(7, "textDocument/definition", &usage)["uri"],
        uri("custom/stream.syl").as_str()
    );
    assert_eq!(Handle::from_path(&path).unwrap(), original);
    reload(&mut server, "# restore", "Restored");
    assert_eq!(
        server.request(8, "textDocument/definition", &usage),
        definition
    );
    assert_eq!(server.request(9, "textDocument/references", &decl), refs);
    assert_eq!(Handle::from_path(&path).unwrap(), original);
}
