"""Test independent language servers in a comparison package without the debugger."""
import argparse
import json
from pathlib import Path
import subprocess
import sys
from threading import Timer

INSTALL = Path(__file__).resolve().parents[2] / "tools/distribution/install.py"


def frame(method, params, identity=None):
    message = dict(jsonrpc="2.0", method=method)
    if params is not None:
        message["params"] = params
    if identity is not None:
        message["id"] = identity
    raw = json.dumps(message).encode()
    return f"Content-Length: {len(raw)}\r\n\r\n".encode() + raw


def reply(stream, identity):
    while True:
        headers = {}
        while (line := stream.readline()) != b"\r\n":
            if not line:
                raise EOFError("server closed before replying")
            key, value = line.split(b":", 1)
            headers[key.lower()] = value
        response = json.loads(stream.read(int(headers[b"content-length"])))
        if response.get("id") == identity:
            if "error" in response:
                raise AssertionError(response)
            return response["result"]


def check_server(server, work):
    with subprocess.Popen([server], cwd=work, stdin=subprocess.PIPE,
                          stdout=subprocess.PIPE) as proc:
        timer = Timer(15, proc.kill)
        timer.start()
        try:
            proc.stdin.write(frame("initialize", {"capabilities": {}, "rootUri": work.as_uri()}, 1))
            proc.stdin.flush()
            if not reply(proc.stdout, 1)["capabilities"]["definitionProvider"]:
                raise AssertionError("missing definition provider")
            proc.stdin.write(frame("initialized", {}) + frame("shutdown", None, 2))
            proc.stdin.flush()
            if reply(proc.stdout, 2) is not None:
                raise AssertionError("unexpected shutdown response")
            proc.stdin.write(frame("exit", None))
            proc.stdin.close()
            if proc.wait() != 0:
                raise AssertionError("server terminated abnormally")
        finally:
            timer.cancel()
            if proc.poll() is None:
                proc.kill()
    print(server.name, "initialized with definition support and shut down")


def check(lab, tools, out):
    if (lab / "tools/debug").exists():
        raise ValueError("stage the comparison inputs without tools/debug")
    out.mkdir(parents=True)
    cmd = [sys.executable, "-IB", INSTALL]
    package = out / "comparison.tar.gz"
    pack = [*cmd, "pack", "--lab", lab, "--sylc", tools / "sylc",
            "--sylc-c", tools / "sylc-c", "--assembly", tools / "syl-assembly",
            "--base-lsp", tools / "syl_lsp-base", "--lsp", tools / "syl_lsp",
            "--validation", "--out", package]
    failure = subprocess.run([*pack, "--debug"], text=True, capture_output=True, timeout=60)
    if failure.returncode <= 0 or "missing tools/debug" not in failure.stderr or package.exists():
        raise AssertionError(failure)
    checksum = subprocess.check_output(pack, text=True, timeout=90).strip()
    sdk = out / "sdk"
    subprocess.run([*cmd, "install", package, "--sha256", checksum, "--prefix", sdk],
                   check=True, timeout=90)
    if (sdk / "cpu-lab/tools/debug").exists() or not (sdk / "cpu-lab/tools/matrix/run.py").is_file():
        raise AssertionError("unexpected comparison contents")
    for variant, name in (("B", "syl_lsp-base"), ("C", "syl_lsp")):
        work = out / variant
        subprocess.run([sys.executable, "-IB", sdk / "install.py", "init", variant, work],
                       check=True, timeout=30)
        check_server(sdk / "bin" / name, work)
    print("comparison archive", checksum)


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    for name in ("lab", "tools", "out"):
        cli.add_argument(name, type=Path)
    args = cli.parse_args()
    check(args.lab.resolve(), args.tools.resolve(), args.out.resolve())
