"""Exercise real smart HTTPS Git on loopback, with a disposable private CA."""

import json
import os
from pathlib import Path
import shutil
import ssl
import subprocess
import sys
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from tempfile import TemporaryDirectory
from threading import Thread
from urllib.parse import urlsplit


def run(cwd, env, *args, expected=0, payload=None):
    result = subprocess.run(
        args, cwd=cwd, env=env, input=payload, capture_output=True, timeout=30
    )
    if result.returncode != expected:
        raise AssertionError(
            f"{args} returned {result.returncode}, expected {expected}\n"
            + result.stderr.decode(errors="replace")
        )
    return result.stderr if expected else result.stdout


def server_context(root, env):
    (root / "ca.cfg").write_text(
        "[req]\nprompt=no\ndistinguished_name=dn\nx509_extensions=ca\n"
        "[dn]\nCN=Syl ephemeral Git test CA\n[ca]\n"
        "basicConstraints=critical,CA:TRUE\nkeyUsage=critical,keyCertSign\n"
    )
    (root / "server.cfg").write_text(
        "subjectAltName=IP:127.0.0.1\nbasicConstraints=critical,CA:FALSE\n"
        "extendedKeyUsage=serverAuth\n"
    )
    request = ["openssl", "req", "-new", "-newkey", "rsa:2048", "-nodes"]
    run(root, env, *request, "-x509", "-days", "1", "-config", "ca.cfg",
        "-keyout", "ca.key", "-out", "test CA.pem")
    run(root, env, *request, "-subj", "/CN=127.0.0.1",
        "-keyout", "server.key", "-out", "server.csr")
    run(root, env, "openssl", "x509", "-req", "-days", "1",
        "-in", "server.csr", "-CA", "test CA.pem", "-CAkey", "ca.key",
        "-CAcreateserial", "-extfile", "server.cfg", "-out", "server.pem")
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    context.load_cert_chain(root / "server.pem", root / "server.key")
    return context


def git_server(root, env, requests):
    class Handler(BaseHTTPRequestHandler):
        def handle(self):
            # An untrusted server certificate causes the client to disconnect
            # before any HTTP request arrives.
            try:
                super().handle()
            except (BrokenPipeError, ConnectionResetError):
                pass

        def serve(self):
            path = urlsplit(self.path)
            requests.append((self.command, self.path, "Authorization" in self.headers))
            if (self.command, path.path, path.query) not in {
                ("GET", "/ip.git/info/refs", "service=git-upload-pack"),
                ("POST", "/ip.git/git-upload-pack", ""),
            } or "Authorization" in self.headers:
                self.send_error(403)
                return
            length = int(self.headers.get("Content-Length", "0"))
            cgi = dict(
                env, GIT_PROJECT_ROOT=str(root), GIT_HTTP_EXPORT_ALL="1",
                REQUEST_METHOD=self.command, PATH_INFO=path.path,
                QUERY_STRING=path.query, CONTENT_LENGTH=str(length),
                CONTENT_TYPE=self.headers.get("Content-Type", ""),
                HTTP_GIT_PROTOCOL=self.headers.get("Git-Protocol", ""),
            )
            result = run(root, cgi, "git", "http-backend", payload=self.rfile.read(length))
            headers, body = result.split(b"\r\n\r\n", 1)
            self.send_response(200)
            for line in headers.decode("ascii").splitlines():
                name, value = line.split(":", 1)
                self.send_header(name, value.strip())
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        do_GET = do_POST = serve

    context = server_context(root, env)
    server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    server.socket = context.wrap_socket(server.socket, server_side=True)
    return server


def exercise(root, sylc):
    env = dict(PATH=os.environ["PATH"], HOME=str(root), GIT_CONFIG_NOSYSTEM="1",
               GIT_TERMINAL_PROMPT="0", LC_ALL="C")
    source = root / "source"
    run(root, env, "git", "init", "--template=", "--separate-git-dir=ip.git", "source")
    (source / "syl.toml").write_text(
        "schema_version=1\n[project]\nname='gates'\nversion='1.0.0'\n"
        "[ip]\nfiles=['vendor.bin']\n"
    )
    (source / "core.syl").write_text("bundle Flag { data: Bit }\n")
    ip = b"\x00\xff\r\n"
    (source / "vendor.bin").write_bytes(ip)
    run(source, env, "git", "add", ".")
    run(source, env, "git", "-c", "user.name=Fixture", "-c",
        "user.email=fixture@example.invalid", "commit", "-m", "fixture")
    rev = run(source, env, "git", "rev-parse", "HEAD").decode().strip()
    app = root / "app"
    app.mkdir()
    (app / "top.syl").write_text("use gates.core.Flag\ncell Top(i: in Flag) {}\n")
    requests = []
    with git_server(root, env, requests) as server:
        thread = Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            url = f"https://127.0.0.1:{server.server_port}/ip.git"
            (app / "syl.toml").write_text(
                f"schema_version=1\n[dependencies]\ngates={{git='{url}',rev='{rev}'}}\n"
            )
            trusted = dict(env, GIT_SSL_CAINFO=str(root / "test CA.pem"))
            # Verify the server independently, then require normal TLS rejection.
            refs = run(app, trusted, "git", "ls-remote", url, "HEAD")
            assert refs.decode().split()[0] == rev
            requests.clear()
            error = run(app, env, sylc, "deps", "update", "--diagnostics-format", "json",
                        expected=1)
            diagnostic = json.loads(error)["diagnostics"][0]
            assert diagnostic["code"] == "E_DEPENDENCY_FETCH"
            assert "certificate" in diagnostic["message"].lower(), diagnostic
            assert not requests and not (app / "syl.lock").exists()
            print("TLS rejected unknown CA. Direct Git verified the pinned HEAD.", flush=True)
            graph = run(app, trusted, sylc, "deps", "update", "--json")
            package = json.loads(graph)["packages"][0]
            assert package["rev"] == rev and package["git"] == url
            assert "vendor.bin" in package["ip_files"]
            assert any(method == "POST" for method, _, _ in requests)
            assert not any(auth for _, _, auth in requests)
            print("update", package["rev"], package["git"], flush=True)
            lock = (app / "syl.lock").read_bytes()
            shutil.move(app / package["path"], root / "first cache")
            requests.clear()
            run(app, trusted, sylc, "deps", "fetch", "--offline", expected=1)
            assert not requests
            relative = dict(env, GIT_SSL_CAINFO="../test CA.pem")
            assert run(app, relative, sylc, "deps", "fetch", "--json") == graph
            assert any(method == "POST" for method, _, _ in requests)
            assert not any(auth for _, _, auth in requests)
            assert (app / "syl.lock").read_bytes() == lock
            assert (app / package["path"] / "vendor.bin").read_bytes() == ip
            print("locked fetch", requests, flush=True)
        finally:
            server.shutdown()
            thread.join()
    offline = dict(env, PATH="")
    assert run(app, offline, sylc, "deps", "check", "--offline", "--json") == graph
    run(app, offline, sylc, "check")
    print("offline verification and compilation passed with empty PATH")


if __name__ == "__main__":
    with TemporaryDirectory(prefix="syl-https-test-") as directory:
        exercise(Path(directory), Path(sys.argv[1]).resolve())
