"""One-shot stdio client. Compare the complete native focus reports."""

import json
import time
import subprocess

from build import read, require


def send(server, method, params, request=None):
    msg = dict(jsonrpc="2.0", method=method, params=params)
    if request is not None:
        msg["id"] = request
    body = json.dumps(msg).encode()
    server.stdin.write(f"Content-Length: {len(body)}\r\n\r\n".encode() + body)
    server.stdin.flush()
    if request is None:
        return
    while True:
        headers = {}
        while True:
            line = server.stdout.readline()
            require(line, "editor closed the connection")
            if not line.strip():
                break
            name, value = line.split(b":", 1)
            headers[name.lower()] = value.strip()
        reply = json.loads(server.stdout.read(int(headers[b"content-length"])))
        if reply.get("id") == request:
            return reply


def compare(args, signal, expected):
    server = subprocess.Popen([args.lsp, "--stdio"], stdin=subprocess.PIPE,
                              stdout=subprocess.PIPE, cwd=args.root)
    try:
        init = send(server, "initialize", dict(rootUri=args.root.as_uri(), capabilities={}), 1)
        caps = init["result"]["capabilities"]["experimental"]
        require(caps["sylInspectInstance"]["version"] == 1, "missing pinned inspection")
        send(server, "initialized", {})
        doc = dict(uri=args.source.as_uri(), version=1)
        send(server, "textDocument/didOpen",
             dict(textDocument=dict(doc, languageId="syl", text=args.source.read_bytes().decode())))
        params = dict(textDocument=doc, instance=read(args.out / "instance.json"), signal=signal,
                      focus=True, maxDepth=2, maxPaths=8)
        for request in range(2, 102):
            reply = send(server, "syl/inspect", params, request)
            if reply.get("error", {}).get("code") != -32800:
                break
            time.sleep(0.05)
        require("result" in reply, f"editor rejected inspection: {reply}")
        require(reply["result"]["inspection"] == expected, "CLI/editor disagreement")
        send(server, "shutdown", None, 102)
        send(server, "exit", None)
    finally:
        server.stdin.close()
        try:
            server.wait(timeout=3)
        except subprocess.TimeoutExpired:
            server.kill()
            server.wait()
        server.stdout.close()
