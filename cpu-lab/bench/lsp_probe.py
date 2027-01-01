#!/usr/bin/env python3
"""Measure validated definition and versioned diagnostics through Syl LSP."""

import argparse
from collections import Counter
from contextlib import contextmanager
import json
import os
from pathlib import Path
from queue import Empty, Queue
import shutil
from subprocess import PIPE, Popen, TimeoutExpired
from threading import Thread
from time import monotonic_ns

from meter import digest, rank, write_json


class Session:
    def __init__(self, process, transcript, timeout, trace_log=None, healthy=False):
        self.process = process
        self.transcript = transcript
        self.timeout_ns = int(timeout * 1e9)
        self.trace_log = trace_log
        self.received = Queue()
        self.sequence = 0
        self.healthy = healthy
        self.expected_error = None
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

    def mark(self, label, operation):
        if self.trace_log is not None:
            marker = json.dumps({"label": label, "operation": operation})
            self.trace_log.write(("SYL_PROBE_WINDOW " + marker + "\n").encode())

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

    def receive(self, remaining):
        arrived, reply = self.received.get(timeout=max(0, remaining))
        if isinstance(reply, Exception):
            raise reply
        self.record("server", arrived, reply)
        if self.healthy and reply.get("method") == "textDocument/publishDiagnostics":
            params = reply["params"]
            for diagnostic in params["diagnostics"]:
                identity = params["uri"], params.get("version"), diagnostic.get("code")
                if diagnostic.get("severity", 1) == 1 and identity != self.expected_error:
                    raise ValueError(f"unexpected workspace diagnostic: {identity!r}")
        if "id" in reply and "method" in reply:
            method = reply["method"]
            response = {"jsonrpc": "2.0", "id": reply["id"]}
            if method == "workspace/configuration":
                response["result"] = [None] * len(reply["params"]["items"])
            elif method in ("client/registerCapability", "window/workDoneProgress/create"):
                response["result"] = None
            else:
                response["error"] = {"code": -32601, "message": "Unsupported client request"}
            self.send_message(response)
        return arrived, reply

    def wait(self, started, match):
        deadline = started + self.timeout_ns
        while True:
            remaining = (deadline - monotonic_ns()) / 1e9
            try:
                arrived, reply = self.receive(remaining)
            except Empty as error:
                raise TimeoutError("language server response deadline exceeded") from error
            if match(reply):
                return (arrived - started) / 1e6, reply

    def health_window(self):
        if not self.healthy:
            return
        milliseconds = 750
        deadline = monotonic_ns() + milliseconds * 1_000_000
        while monotonic_ns() < deadline:
            try:
                self.receive((deadline - monotonic_ns()) / 1e9)
            except Empty:
                break
        self.record("probe", monotonic_ns(), {"phase": "workspace_warmed", "observation_ms": milliseconds})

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


def open_fixture(root, source, base, session):
    session.request("initialize", {
        "rootUri": root.as_uri(),
        "workspaceFolders": [{"uri": root.as_uri(), "name": root.name}],
        "capabilities": {"textDocument": {"publishDiagnostics": {"versionSupport": True}}},
    })
    session.send("initialized", {})
    doc = {"uri": source.as_uri(), "version": 1}
    start = session.send(
        "textDocument/didOpen",
        {"textDocument": {**doc, "languageId": "syl", "text": base}},
    )
    session.diagnostic(start, doc, lambda codes: not codes)
    return doc


def navigate(root, spec, session, doc, label=None):
    if label is not None:
        session.mark(label, "begin")
    elapsed, result = session.request(
        "textDocument/definition", {"textDocument": doc, "position": spec["position"]}
    )
    if label is not None:
        session.mark(label, "end")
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


@contextmanager
def client(root, executable, log, transcript, args):
    env = dict(os.environ, SYL_QUERY_TRACE="1" if args.trace_queries else "0")
    process = Popen([executable, "--stdio"], cwd=root, stdin=PIPE, stdout=PIPE, stderr=log, env=env)
    try:
        session = Session(
            process, transcript, args.timeout, log if args.trace_queries else None,
            healthy=getattr(args, "require_healthy_workspace", False),
        )
        yield session
        session.request("shutdown", None)
        session.send("exit", None)
        process.stdin.close()
        if process.wait(timeout=10):
            raise ValueError("language server exited abnormally")
    finally:
        if process.poll() is None:
            process.terminate()
            try:
                process.wait(timeout=3)
            except TimeoutExpired:
                process.kill()
                process.wait()


def measure(root, source, spec, executable, log, transcript, args):
    def connect():
        return client(root, executable, log, transcript, args)

    base = source.read_text()
    with connect() as session:
        doc = open_fixture(root, source, base, session)
        navigate(root, spec, session, doc)
        session.health_window()
        raw = {
            "navigation": [
                navigate(root, spec, session, doc, f"navigation/{index + 1}")
                for index in range(21)
            ]
        }
    for name, edit in spec.get("edits", {}).items():
        before, after = edit["before"], edit["after"]
        if base.count(before) != 1:
            raise ValueError(f"edit anchor {name} must match exactly once")
        changed = base.replace(before, after)
        duration = []
        for index in range(21):
            with connect() as session:
                doc = open_fixture(root, source, base, session)
                navigate(root, spec, session, doc)
                session.health_window()
                label = f"{name}/{index + 1}"
                session.mark(label, "begin")
                doc["version"] += 1
                session.expected_error = doc["uri"], doc["version"], edit["code"]
                start = session.send(
                    "textDocument/didChange", {"textDocument": doc, "contentChanges": [{"text": changed}]}
                )
                duration.append(session.diagnostic(start, doc, lambda codes: edit["code"] in codes))
                session.mark(label, "end")
        raw[name] = duration
    return raw


def trace_counts(log):
    windows = {}
    active = None
    events = 0
    for line in log.splitlines():
        if line.startswith("SYL_PROBE_WINDOW "):
            mark = json.loads(line.partition(" ")[2])
            if mark["operation"] == "begin" and active is None:
                active = mark["label"]
                windows[active] = Counter()
            elif mark["operation"] == "end" and active == mark["label"]:
                active = None
            else:
                raise ValueError(f"invalid query measurement boundary {mark!r}")
        elif line.startswith("SYL_QUERY_TRACE "):
            event = json.loads(line.partition(" ")[2])
            if event["event"] != "will_execute":
                continue
            events += 1
            if active is not None:
                query = event["query"].split("(", 1)[0]
                windows[active][query] += 1
    if not events or active is not None:
        raise ValueError("trace build produced no query events or ended during measurement")
    return {"events": events, "windows": windows}

def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("spec", type=Path)
    parser.add_argument("--root", required=True, type=Path)
    parser.add_argument("--lsp", default="syl_lsp")
    parser.add_argument("--output", required=True, type=Path)
    parser.add_argument("--timeout", type=float, default=15.0)
    parser.add_argument("--trace-queries", action="store_true")
    parser.add_argument("--require-healthy-workspace", action="store_true")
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
        "traced": args.trace_queries,
        "required_healthy_workspace": args.require_healthy_workspace,
    })
    server_log = args.output / "server.log"
    with server_log.open("ab", buffering=0) as log, (args.output / "lsp.jsonl").open("w") as transcript:
        raw = measure(root, source, spec, executable, log, transcript, args)
    write_json(args.output / "samples_ms.json", raw)
    if args.trace_queries:
        write_json(args.output / "query_counts.json", trace_counts(server_log.read_text()))
        return 0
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
