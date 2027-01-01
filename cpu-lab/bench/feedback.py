"""Measure one fresh LSP session against a staged CPU contribution."""

import argparse
import json
from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parent))
from lsp_probe import client, navigate, open_fixture


def spec_for(path, source, edit):
    lines = source.splitlines()
    line, = [i for i, row in enumerate(lines) if "result := quotient" in row]
    dest, = [i for i, row in enumerate(lines) if "reg quotient:" in row]
    position = {"line": line, "character": lines[line].index("quotient") + 1}
    spec = {"position": position, "definition": {"path": path, "line": dest}}
    if edit == "body":
        before = "result := quotient"
        after = before + "\n    result := quotient"
        code = "E_MIDDLE_DUPLICATE_HARDWARE_DRIVER"
        expected = {line, line + 1}
    elif edit == "signature":
        before = "out_tag: out UInt<T>, result: out UInt<32>,"
        after = before.replace("UInt<32>", "MissingResult")
        code = "E_MIDDLE_UNKNOWN_TYPE"
        expected = {next(i for i, row in enumerate(lines) if before in row)}
    else:
        raise ValueError("unknown contribution edit")
    if source.count(before) != 1:
        raise ValueError("ambiguous edit anchor")
    return spec, source.replace(before, after), code, expected


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", required=True, type=Path)
    parser.add_argument("--lsp", required=True)
    parser.add_argument("--output", required=True, type=Path)
    parser.add_argument("--edit", required=True, choices=("body", "signature"))
    parser.add_argument("--timeout", type=int, default=60)
    args = parser.parse_args()
    args.trace_queries = False
    root = args.root.resolve()
    name = "extensions/fx.syl"
    source = root / name
    text = source.read_text()
    spec, changed, code, expected = spec_for(name, text, args.edit)
    with (args.output / "server.log").open("wb") as log, (args.output / "lsp.jsonl").open("w") as transcript:
        with client(root, args.lsp, log, transcript, args) as session:
            doc = open_fixture(root, source, text, session)
            navigate(root, spec, session, doc)
            doc["version"] += 1
            start = session.send("textDocument/didChange", {
                "textDocument": doc, "contentChanges": [{"text": changed}],
            })

            def matches(message):
                params = message.get("params", {})
                return (message.get("method") == "textDocument/publishDiagnostics"
                        and params.get("uri") == doc["uri"] and params.get("version") == doc["version"]
                        and any(d.get("code") == code and d["range"]["start"]["line"] in expected
                                for d in params["diagnostics"]))

            elapsed, reply = session.wait(start, matches)
            counters = Path(f"/proc/{session.process.pid}/status").read_text().splitlines()
            peak = next(int(line.split()[1]) for line in counters if line.startswith("VmHWM:"))
    print(json.dumps({"samples_ns": [round(elapsed * 1e6)], "server_hwm_kib": peak,
                      "code": code, "diagnostics": reply["params"]["diagnostics"]}))


if __name__ == "__main__":
    main()
