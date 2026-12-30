#!/usr/bin/env python3
"""Measure validated definition and versioned diagnostics through Syl LSP."""

import argparse
import json
from pathlib import Path
from queue import Empty, Queue
import shutil
from subprocess import PIPE, Popen, TimeoutExpired
from threading import Thread
from time import monotonic_ns

from meter import digest, rank, write_json


class Session:
    def __init__(self, process, transcript, timeout):
        self.process = process
        self.transcript = transcript
        self.timeout_ns = int(timeout * 1e9)
        self.received = Queue()
        self.sequence = 0
        Thread(target=self.listen, daemon=True).start()

    def listen(self):
        try:
            while True:
                headers = {}
                while True:
                    line = self.process.stdout.readline()
                    if not line:
                        raise EOFError("language server closed its output")
                    if not line.strip():
                        break
                    name, value = line.split(b":", 1)
                    headers[name.lower()] = value.strip()
                body = self.process.stdout.read(int(headers[b"content-length"]))
                self.received.put((monotonic_ns(), json.loads(body)))
        except (EOFError, KeyError, ValueError) as error:
            self.received.put((monotonic_ns(), error))

    def record(self, direction, timestamp, message):
        self.transcript.write(json.dumps({"direction": direction, "timestamp_ns": timestamp,
                                          "message": message}, ensure_ascii=False) + "\n")
        self.transcript.flush()

    def send_message(self, message):
        data = json.dumps(message, ensure_ascii=False).encode("utf-8")
        body = f"Content-Length: {len(data)}\r\n\r\n".encode() + data
        timestamp = monotonic_ns()
        self.process.stdin.write(body)
        self.process.stdin.flush()
        self.record("client", timestamp, message)
        return timestamp

    def send(self, method, params):
        message = {"jsonrpc": "2.0", "method": method}
        if params is not None:
            message["params"] = params
        return self.send_message(message)

    def wait(self, started, match):
        deadline = started + self.timeout_ns
        while True:
            remaining = (deadline - monotonic_ns()) / 1e9
            try:
                arrived, reply = self.received.get(timeout=max(0, remaining))
            except Empty as error:
                raise TimeoutError("language server response deadline exceeded") from error
            if isinstance(reply, Exception):
                raise reply
            self.record("server", arrived, reply)
            if match(reply):
                return (arrived - started) / 1e6, reply
            if "id" in reply and "method" in reply:
                # Workspace configuration requests have no client overrides in this fixture.
                method = reply["method"]
                response = {"jsonrpc": "2.0", "id": reply["id"]}
                if method == "workspace/configuration":
                    response["result"] = [None] * len(reply["params"]["items"])
                elif method in ("client/registerCapability", "window/workDoneProgress/create"):
                    response["result"] = None
                else:
                    response["error"] = {"code": -32601, "message": "Unsupported client request"}
                self.send_message(response)

    def request(self, method, params):
        self.sequence += 1
        number = self.sequence
        message = {"jsonrpc": "2.0", "method": method, "id": number}
        if params is not None:
            message["params"] = params
        started = self.send_message(message)
        elapsed, reply = self.wait(started, lambda message: "method" not in message and message.get("id") == number)
        if "error" in reply:
            raise ValueError(f"{method} returned {reply['error']}")
        return elapsed, reply["result"]

    def diagnostic(self, started, doc, expected):
        def match(reply):
            params = reply.get("params", {})
            return (
                reply.get("method") == "textDocument/publishDiagnostics"
                and params["uri"] == doc["uri"] and params.get("version") == doc["version"]
                and expected(set(item.get("code") for item in params["diagnostics"]))
            )

        elapsed, _ = self.wait(started, match)
        return elapsed


def measure(root, source, spec, session):
    session.request("initialize", {
        "rootUri": root.as_uri(),
        "workspaceFolders": [{"uri": root.as_uri(), "name": root.name}],
        "capabilities": {"textDocument": {"publishDiagnostics": {"versionSupport": True}}},
    })
    session.send("initialized", {})
    base = source.read_text()
    doc = {"uri": source.as_uri(), "version": 1}
    start = session.send(
        "textDocument/didOpen",
        {"textDocument": {**doc, "languageId": "syl", "text": base}},
    )
    session.diagnostic(start, doc, lambda codes: not codes)

    def navigate():
        elapsed, result = session.request(
            "textDocument/definition", {"textDocument": doc, "position": spec["position"]}
        )
        expected = spec["definition"]
        destination = ((root / expected["path"]).resolve()).as_uri()
        targets = result if isinstance(result, list) else [result] if result else []
        if not any(
            location.get("uri", location.get("targetUri")) == destination
            and location.get("range", location.get("targetSelectionRange"))["start"]["line"]
            == expected["line"]
            for location in targets
        ):
            raise ValueError(f"definition resolved outside registered location: {targets}")
        return elapsed

    navigate()
    raw = {"navigation": [navigate() for _ in range(21)]}
    for name, edit in spec.get("edits", {}).items():
        before, after = edit["before"], edit["after"]
        if base.count(before) != 1:
            raise ValueError(f"edit anchor {name} must match exactly once")
        changed = base.replace(before, after)
        duration = []
        for _ in range(21):
            doc["version"] += 1
            start = session.send(
                "textDocument/didChange", {"textDocument": doc, "contentChanges": [{"text": changed}]}
            )
            duration.append(session.diagnostic(start, doc, lambda codes: edit["code"] in codes))
            doc["version"] += 1
            start = session.send(
                "textDocument/didChange", {"textDocument": doc, "contentChanges": [{"text": base}]}
            )
            session.diagnostic(start, doc, lambda codes: not codes)
        raw[name] = duration
    return raw


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("spec", type=Path)
    parser.add_argument("--root", required=True, type=Path)
    parser.add_argument("--lsp", default="syl_lsp")
    parser.add_argument("--output", required=True, type=Path)
    parser.add_argument("--timeout", type=float, default=15.0)
    args = parser.parse_args()
    root = args.root.resolve()
    spec = json.loads(args.spec.read_bytes())
    source = (root / spec["source"]).resolve()
    if not source.is_relative_to(root):
        parser.error("fixture source must be under --root")
    executable = Path(shutil.which(args.lsp) or args.lsp).resolve(strict=True)
    args.output.mkdir(parents=True)
    write_json(args.output / "inputs.json", {
        "spec_sha256": digest(args.spec),
        "source_sha256": digest(source),
        "lsp_sha256": digest(executable),
        "lsp_path": str(executable),
    })
    with (args.output / "server.log").open("wb") as log, (args.output / "lsp.jsonl").open("w") as transcript:
        process = Popen([executable, "--stdio"], cwd=root, stdin=PIPE, stdout=PIPE, stderr=log)
        try:
            session = Session(process, transcript, args.timeout)
            raw = measure(root, source, spec, session)
            session.request("shutdown", None)
            session.send("exit", None)
            if process.wait(timeout=3):
                raise ValueError("language server exited abnormally")
        finally:
            if process.poll() is None:
                process.terminate()
                try:
                    process.wait(timeout=3)
                except TimeoutExpired:
                    process.kill()
                    process.wait()
    write_json(args.output / "samples_ms.json", raw)
    summary = {
        name: {f"{name}_p{p}_ms": rank(values, p) for p in (50, 95)}
        for name, values in raw.items()
    }
    metrics = {key: value for result in summary.values() for key, value in result.items()}
    write_json(args.output / "metrics.json", metrics)
    print(json.dumps(metrics))
    return 0 if metrics["navigation_p95_ms"] <= 100 and all(
        metrics[f"{name}_p95_ms"] <= 500 for name in spec.get("edits", {})
    ) else 1


if __name__ == "__main__":
    raise SystemExit(main())
