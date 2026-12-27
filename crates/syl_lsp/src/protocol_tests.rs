//! Test transport for exercising the real JSON-RPC service without extra dependencies.
use crate::{SylLanguageServer, cancellation::CancellationRegistry, drc::BackgroundDrcScheduler};
use serde_json::{Value, json};
use std::{
    io,
    pin::Pin,
    sync::Arc,
    task::{Context, Poll},
    time::Instant,
};
use tokio::{
    io::{AsyncRead, AsyncWrite, ReadBuf},
    sync::mpsc,
    task::JoinHandle,
};
use tower_lsp::Server;

pub(crate) struct TestClient {
    writer: mpsc::UnboundedSender<Vec<u8>>,
    messages: mpsc::UnboundedReceiver<Value>,
    server: JoinHandle<()>,
    reader: JoinHandle<()>,
    pub(crate) host: Arc<tokio::sync::Mutex<syl_session::AnalysisHost>>,
    pub(crate) scheduler: Arc<BackgroundDrcScheduler>,
    pub(crate) registry: Arc<CancellationRegistry>,
}

impl TestClient {
    pub(crate) fn new() -> Self {
        let (writer, input) = mpsc::unbounded_channel();
        let server_input = ChannelReader {
            input,
            buffer: Vec::new(),
        };
        let (output, mut reader) = mpsc::unbounded_channel::<Vec<u8>>();
        let server_output = ChannelWriter { output };
        let (service, socket) = SylLanguageServer::service(false);
        let host = Arc::clone(&service.inner().host);
        let scheduler = Arc::clone(&service.inner().drc_scheduler);
        let registry = Arc::clone(&service.inner().cancellation_registry);
        let server = tokio::spawn(Server::new(server_input, server_output, socket).serve(service));
        let (tx, messages) = mpsc::unbounded_channel();
        let reader = tokio::spawn(async move {
            let mut pending = Vec::new();
            while let Some(chunk) = reader.recv().await {
                pending.extend(chunk);
                while let Some(end) = pending.windows(4).position(|w| w == b"\r\n\r\n") {
                    let header = std::str::from_utf8(&pending[..end]).unwrap();
                    let length = header
                        .lines()
                        .next()
                        .unwrap()
                        .strip_prefix("Content-Length: ")
                        .unwrap()
                        .parse::<usize>()
                        .unwrap();
                    if pending.len() < end + 4 + length {
                        break;
                    }
                    let value =
                        serde_json::from_slice(&pending[end + 4..end + 4 + length]).unwrap();
                    pending.drain(..end + 4 + length);
                    if tx.send(value).is_err() {
                        return;
                    }
                }
            }
        });
        Self {
            writer,
            messages,
            server,
            reader,
            host,
            scheduler,
            registry,
        }
    }

    pub(crate) async fn send(&mut self, value: Value) {
        let body = value.to_string();
        let message = format!("Content-Length: {}\r\n\r\n{body}", body.len());
        self.writer.send(message.into_bytes()).unwrap();
    }

    pub(crate) async fn initialize(&mut self, params: Value) -> Value {
        self.send(json!({"jsonrpc":"2.0", "id":1,"method":"initialize", "params":params}))
            .await;
        let response = self.recv().await;
        assert!(response.get("error").is_none(), "{response}");
        self.send(json!({"jsonrpc":"2.0", "method":"initialized", "params":{}}))
            .await;
        response
    }

    pub(crate) async fn recv(&mut self) -> Value {
        // Stay runnable while a blocking worker finishes: paused time must not
        // auto-advance across either diagnostic debounce boundary.
        let deadline = Instant::now() + std::time::Duration::from_secs(5);
        loop {
            match self.messages.try_recv() {
                Ok(value) => return value,
                Err(mpsc::error::TryRecvError::Empty) => {}
                Err(error) => panic!("test transport closed: {error}"),
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for server message"
            );
            tokio::task::yield_now().await;
        }
    }

    pub(crate) fn try_recv(&mut self) -> Option<Value> {
        self.messages.try_recv().ok()
    }

    pub(crate) async fn settle(&self) {
        for _ in 0..30 {
            tokio::task::yield_now().await;
        }
    }
}

impl Drop for TestClient {
    fn drop(&mut self) {
        self.scheduler.next_generation(&self.registry);
        self.server.abort();
        self.reader.abort();
    }
}

struct ChannelReader {
    input: mpsc::UnboundedReceiver<Vec<u8>>,
    buffer: Vec<u8>,
}
impl AsyncRead for ChannelReader {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        output: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        while self.buffer.is_empty() {
            match self.input.poll_recv(cx) {
                Poll::Ready(Some(chunk)) => self.buffer = chunk,
                Poll::Ready(None) => return Poll::Ready(Ok(())),
                Poll::Pending => return Poll::Pending,
            }
        }
        let count = output.remaining().min(self.buffer.len());
        output.put_slice(&self.buffer[..count]);
        self.buffer.drain(..count);
        Poll::Ready(Ok(()))
    }
}
struct ChannelWriter {
    output: mpsc::UnboundedSender<Vec<u8>>,
}
impl AsyncWrite for ChannelWriter {
    fn poll_write(
        self: Pin<&mut Self>,
        _cx: &mut Context<'_>,
        bytes: &[u8],
    ) -> Poll<io::Result<usize>> {
        Poll::Ready(
            self.output
                .send(bytes.to_vec())
                .map(|_| bytes.len())
                .map_err(|_| io::ErrorKind::BrokenPipe.into()),
        )
    }
    fn poll_flush(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
    fn poll_shutdown(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}

#[tokio::test]
async fn format_document_uses_overlay_and_utf16() {
    let mut client = TestClient::new();
    let init = client.initialize(json!({"capabilities":{}})).await;
    assert_eq!(
        init["result"]["capabilities"]["documentFormattingProvider"],
        true
    );
    let uri = "untitled:syl/format";
    let text = "cell  M( ){} // 💡";
    client.send(json!({"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{"uri":uri,"languageId":"syl","version":1,"text":text}}})).await;
    client.recv().await;
    client.send(json!({"jsonrpc":"2.0","id":2,"method":"textDocument/formatting","params":{"textDocument":{"uri":uri},"options":{"tabSize":4,"insertSpaces":true}}})).await;
    let response = client.recv().await;
    assert_eq!(
        response["result"][0]["newText"], "cell M() {} // 💡\n",
        "{response}"
    );
    assert_eq!(
        response["result"][0]["range"]["end"]["character"],
        text.encode_utf16().count()
    );
}

#[tokio::test]
async fn wire_ports_fields_and_rename_conflicts() {
    let mut client = TestClient::new();
    let init = client.initialize(json!({"capabilities":{}})).await;
    assert_eq!(
        init["result"]["capabilities"]["completionProvider"]["triggerCharacters"],
        json!([".", ":"])
    );
    let uri = "untitled:syl/ports";
    let lines = [
        "bundle Packet { data: Bit, tag: Bit }",
        "cell Foo<W: nat>(word: in UInt<W>, choose: in Bit) -> res: UInt<W> { res := word }",
        "cell Top(count: in UInt<32>, pkt: in Packet) -> y: UInt<32> {",
        "    let inst = place Foo<32>(word: count, choose: pkt.data) y := inst",
        "}",
    ];
    let text = lines.join("\n");
    client.send(json!({"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{"uri":uri,"languageId":"syl","version":1,"text":text}}})).await;
    let publication = client.recv().await;
    assert_eq!(
        publication["params"]["diagnostics"],
        json!([]),
        "{publication}"
    );
    let at =
        |line: usize, name: &str| json!({"line":line,"character":lines[line].find(name).unwrap()});
    for (id, method, name) in [
        (2, "hover", "choose"),
        (3, "definition", "choose"),
        (4, "definition", "data"),
        (5, "references", "data"),
        (6, "rename", "data"),
        (7, "completion", "data"),
        (8, "documentSymbol", "data"),
    ] {
        client.send(json!({"jsonrpc":"2.0","id":id,"method":format!("textDocument/{method}"),"params":{"textDocument":{"uri":uri},"position":at(3,name),"newName":"tag","context":{"includeDeclaration":true,"triggerKind":1}}})).await;
        let reply = client.recv().await;
        let r = &reply["result"];
        match id {
            2 => assert!(
                r["contents"].to_string().contains("choose: in Bit"),
                "{reply}"
            ),
            3 => assert_eq!(r["range"]["start"], at(1, "choose"), "{reply}"),
            4 => assert_eq!(r["range"]["start"], at(0, "data"), "{reply}"),
            5 => assert_eq!(r.as_array().unwrap().len(), 2),
            6 => assert_eq!(reply["error"]["code"], -32602, "{reply}"),
            7 => assert_eq!(r[0]["label"], "data", "{reply}"),
            8 => assert_eq!(
                r[1]["children"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter(|c| c["name"] == "choose")
                    .count(),
                1
            ),
            _ => unreachable!(),
        }
    }
}

#[tokio::test]
async fn wire_placement_completion_omits_occupied_ports() {
    for (keyword, args, ports) in [
        ("place", "x, ", vec!["b: ", "c: "]),
        ("inplace", "c: x, x, ", vec!["b: "]),
        ("place", "a: x, x, ", vec!["c: "]),
    ] {
        let mut client = TestClient::new();
        client.initialize(json!({"capabilities":{}})).await;
        let uri = "untitled:syl/ports";
        let line = format!("cell Top(x: in Bit) {{ {keyword} Foo({args}");
        let text = format!("cell Foo(a: in Bit, b: in Bit, c: in Bit) {{}}\n{line}) }}");
        client.send(json!({"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{"uri":uri,"languageId":"syl","version":1,"text":text}}})).await;
        client.recv().await;
        client.send(json!({"jsonrpc":"2.0","id":2,"method":"textDocument/completion","params":{"textDocument":{"uri":uri},"position":{"line":1,"character":line.len()}}})).await;
        let reply = client.recv().await;
        let items = reply["result"].as_array().unwrap();
        assert_eq!(
            items
                .iter()
                .map(|i| i["insertText"].as_str().unwrap())
                .collect::<Vec<_>>(),
            ports,
            "{line}: {reply}"
        );
    }
}
