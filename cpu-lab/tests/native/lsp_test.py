"""Protocol checks against an installed, locked C DMA project."""
import argparse
from contextlib import contextmanager
import json
import os
from pathlib import Path
import signal
import subprocess
import time


class Client:
    def __init__(self, proc):
        self.proc = proc
        self.serial = 0
        self.diagnostics = []

    def send(self, method, params, serial=None):
        message = dict(jsonrpc="2.0", method=method, params=params)
        if params is None:
            del message["params"]
        if serial is not None:
            message["id"] = serial
        body = json.dumps(message).encode()
        self.proc.stdin.write(f"Content-Length: {len(body)}\r\n\r\n".encode() + body)
        self.proc.stdin.flush()

    def read(self):
        length = None
        while True:
            line = self.proc.stdout.readline()
            if not line:
                raise RuntimeError("syl_lsp exited")
            if line == b"\r\n":
                break
            if line.lower().startswith(b"content-length:"):
                length = int(line.split(b":")[1])
        assert length is not None
        msg = json.loads(self.proc.stdout.read(length))
        if msg.get("method") == "textDocument/publishDiagnostics":
            self.diagnostics.append(msg["params"])
        return msg

    def request(self, method, params, *, error=None):
        for _ in range(50):
            self.serial += 1
            self.send(method, params, self.serial)
            while True:
                reply = self.read()
                if reply.get("id") == self.serial:
                    break
            if reply.get("error", {}).get("code") == -32800:
                time.sleep(0.05)
                continue
            if error is not None:
                assert error in reply.get("error", {}).get("message", ""), reply
                return None
            assert "result" in reply, reply
            return reply["result"]
        raise TimeoutError(method)


@contextmanager
def session(root):
    proc = subprocess.Popen([os.getenv("SYL_LSP", "syl_lsp"), "--stdio"], cwd=root,
                            stdin=subprocess.PIPE, stdout=subprocess.PIPE)
    try:
        client = Client(proc)
        capabilities = {"textDocument": {"publishDiagnostics": {"relatedInformation": True}}}
        client.request("initialize", {"processId": None, "rootUri": root.as_uri(),
                                      "capabilities": capabilities})
        client.send("initialized", {})
        yield client
        client.request("shutdown", None)
        client.send("exit", None)
    finally:
        proc.stdin.close()
        try:
            proc.wait(timeout=4)
        except subprocess.TimeoutExpired:
            proc.kill()
            proc.wait()


def test(root):
    record = json.loads((root / "assembly.json").read_text())
    source = root / "src/bindings/d.syl"
    text = source.read_text()
    uri = source.as_uri()
    doc = {"uri": uri}
    expected = record["hierarchy"][0]["assembly"]
    entry = next(b for b in expected if b["key"] == "memory_address")
    with session(root) as client:
        client.send("textDocument/didOpen", {
            "textDocument": dict(doc, version=1, languageId="syl", text=text)
        })

        def inspect(version):
            response = client.request("syl/inspect", {
                "textDocument": dict(doc, version=version),
                "top": record["instance"]["top"],
                "parameters": record["instance"]["parameters"],
                "signal": "req_addr", "focus": True,
            })
            return response["inspection"]["hierarchy"][0]["assembly"]

        def change(version, value):
            client.send("textDocument/didChange", {
                "textDocument": dict(doc, version=version), "contentChanges": [{"text": value}]
            })

        assert inspect(1) == json.loads(json.dumps(expected).replace('"src/', f'"{root.as_uri()}/src/'))
        pos = entry["offer"]["range"]["start"].copy()
        pos["character"] += len("fabric.")
        query = {"textDocument": doc, "position": pos}
        target = client.request("textDocument/definition", query)
        assert target["uri"] == (root / "vendor/dma/dma.syl").as_uri(), target
        completion = client.request("textDocument/completion", query)
        items = completion if isinstance(completion, list) else completion["items"]
        assert any(x["label"] == "req_addr" for x in items)
        assert all(x["label"] != "req_ready" for x in items)
        client.request("textDocument/rename", dict(query, newName="bad_edit"),
                       error="read-only")
        query["position"] = entry["offer"]["range"]["start"]
        edit = client.request("textDocument/rename", dict(query, newName="copy_engine"))
        assert len(edit["changes"][uri]) == 6, edit
        change(2, "// 提示 💡\n" + text)
        shifted = inspect(2)
        assert shifted[0]["offer"]["byte_start"] == expected[0]["offer"]["byte_start"] + len(
            "// 提示 💡\n".encode())
        change(3, text.replace("@assembly()", "@assembly()\n@offer(memory_address, fabric.req_data)"))
        while not any(d["uri"] == uri and "ambiguous" in item["message"] and
                      len(item.get("relatedInformation", [])) >= 2
                      for d in client.diagnostics for item in d["diagnostics"]):
            client.read()
        change(4, text)
        assert inspect(4) == json.loads(json.dumps(expected).replace('"src/', f'"{root.as_uri()}/src/'))
    print("CLI/LSP assembly, definition, completion, rename, edit, conflict and recovery passed")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("project", type=Path)
    args = parser.parse_args()
    signal.alarm(90)
    test(args.project.resolve())
