"""Exercise an external installation from a pinned archive, using no checkout tools."""
import argparse
import hashlib
import json
from pathlib import Path
import shutil
import subprocess
import sys

INSTALL = Path(__file__).resolve().parents[2] / "tools/distribution/install.py"
PYTHON = [sys.executable, "-IB"]


def require(ok, message):
    if not ok:
        raise AssertionError(message)


def audit_dma(root, work, bindings, lock, run, compiler):
    installed = root / "C-D"
    source = bindings / "bindings/d.syl"
    checked = installed / "src/bindings/d.syl"
    digest = hashlib.sha256(source.read_bytes()).hexdigest()
    require(digest == lock["files"]["cpu-lab/profiles/c/bindings/d.syl"],
            "unlocked native DMA binding")

    def inputs(record):
        return [i["sha256"] for i in json.loads(record.read_bytes())["inputs"]
                if Path(i["path"]).name == "d.syl"]

    require(inputs(installed / "instance.json") == [digest], "wrong installed DMA input")
    board = root / "board-instance.json"
    cmd = [compiler, "instance", work / "soc/system/io.syl", "--top", "BoardIo",
           "--package-root", work, "--package-root"]
    run(*cmd, bindings, "--out", board, cwd=work)
    require(inputs(board) == [digest], "BoardIo did not consume the audited DMA input")

    # An isolated replacement hides the public cell, leaving the DMA fabric available.
    # A direct fabric instantiation would still build in this environment.
    shadow = root / "without-dma-top"
    shutil.copytree(bindings / "bindings", shadow / "bindings")
    hidden = shadow / "bindings/d.syl"
    body = hidden.read_text()
    require(body.count("cell DmaTop<") == 1, "expected a single public DMA top")
    hidden.chmod(0o644)
    hidden.write_text(body.replace("cell DmaTop<", "cell HiddenDmaTop<"))
    rejected = root / "unexpected-board.json"
    run(*cmd, shadow, "--out", rejected, cwd=work, reject="DmaTop")
    require(not rejected.exists(), "published a board instance with a missing DMA cell")
    require(source.read_bytes() == checked.read_bytes(), "DMA binding changed during audit")
    return digest


def check_dma_fault(system, evidence, digest):
    hit = json.loads(evidence.read_bytes())
    board = json.loads((system / "result.json").read_bytes())["io"]
    require(hit["binding"] == digest and hit["baseline"] == board != hit["source"],
            "DMA fault did not isolate the recorded board")
    with (system / "pins.jsonl").open() as stream:
        for cycle, line in enumerate(stream):
            _, pre, _ = json.loads(line)
            if pre["dma_req"] and pre["dma_write"]:
                require((hit["cycle"], hit["channel"], hit["address"]) ==
                        (cycle, pre["dma_id"], pre["dma_addr"]), "wrong first DMA write")
                require(hit["expected"] == pre["dma_data"] and
                        hit["observed"] == pre["dma_data"] ^ 1, "wrong DMA data corruption")
                return
    raise AssertionError("no DMA write recorded")


def check(args):
    root = args.out.resolve()
    root.mkdir(parents=True)
    sdk = root / "sdk"
    home = root / "home"
    home.mkdir()
    env = dict(HOME=str(home), PATH=f"{sdk}/bin:/usr/bin:/bin",
               CARGO_NET_OFFLINE="true", LC_ALL="C.UTF-8")
    log = root / "commands.jsonl"

    def run(*argv, reject=None, cwd=root):
        proc = subprocess.run(argv, cwd=cwd, env=env, text=True, stdout=subprocess.PIPE,
                              stderr=subprocess.STDOUT, timeout=1200)
        with log.open("a") as file:
            print(json.dumps(dict(args=list(map(str, argv)), cwd=str(cwd), code=proc.returncode,
                                  output=proc.stdout, expected_error=reject)), file=file)
        if reject:
            require(proc.returncode > 0 and reject in proc.stdout, (argv, proc.stdout))
        else:
            require(proc.returncode == 0, (argv, proc.stdout))

    command = [*PYTHON, INSTALL, "install", args.archive.resolve(), "--prefix", sdk, "--sha256"]
    run(*command, "bad", reject="archive checksum mismatch")
    require(not sdk.exists(), "unverified archive extracted")
    run(*command, args.sha256, "--only", "B", reject="invalid choice")
    require(not sdk.exists(), "wrong candidate extracted")
    run(*command, args.sha256, *(["--only", args.only] if args.only else []))
    installer = [*PYTHON, sdk / "install.py"]
    lock = sdk / "lock.json"
    initial = lock.read_bytes()
    require(json.loads(initial)["variants"] == "C", "wrong variants")
    for other in ("A", "B"):
        run(*installer, "init", other, root / other, reject="candidate not installed")
        require(not (root / other).exists(), "rejected init created files")
    work = root / "C"
    run(*installer, "init", "C", work)
    for path in ("manual", "profiles/b", "tools/assembly", "tests/assembly",
                 "bin/syl-assembly", "bin/sylc", "bin/syl_lsp-base"):
        base = sdk if path.startswith("bin/") else sdk / "cpu-lab"
        require(not (base / path).exists(), f"unexpected SDK component {path}")
        require(not (work / path).exists(), f"unexpected project component {path}")
    env.update(SYLC=str(sdk / "bin/sylc-c"), CPU_LAB=str(work))
    for name in ("cores", "packages", "dma"):
        require((work / name).resolve() == sdk / "cpu-lab" / name, name)
    for host in ("V0", "P0", "D"):
        dest = root / f"C-{host}"
        cmd = [*PYTHON, "profiles/c/install.py", "--profile", host, "--lab", work]
        record = dest / "assembly.json"
        run(*cmd, "--out", dest, cwd=work)
        if host != "D":
            edit = [*cmd, "--param", "ADD1=false"]
            run(*edit, "--out", root / f"C-{host}-stale", "--verify", record,
                reject="stale", cwd=work)
            changed = root / f"C-{host}-single"
            run(*edit, "--out", changed, cwd=work)
            require(json.loads(record.read_bytes())["rtl_sha256"] !=
                    json.loads((changed / "assembly.json").read_bytes())["rtl_sha256"],
                    "removing ADD4 installation left RTL unchanged")
        run(*cmd, "--out", root / f"C-{host}-again", "--verify", record, cwd=work)
    run(*installer, "verify", sdk)
    print("V0, P0 and DMA installations passed", flush=True)

    if args.system:
        bindings = work / "profiles/c"
        for host in ("V11", "P"):
            dest = root / f"C-{host}"
            cmd = [*PYTHON, work / "profiles/c/install.py", "--profile", host,
                   "--lab", work]
            run(*cmd, "--out", dest)
            run(*cmd, "--out", root / f"C-{host}-again", "--verify",
                dest / "assembly.json")
        for mode in ("classify", "recovery"):
            run(*PYTHON, work / "tests/native/system_test.py", "--lab", work,
                "--out", root / mode, *(["--recovery"] if mode == "recovery" else []))
        run(*PYTHON, work / "tests/native/products_test.py", "--lab", work,
            "--out", root / "native-hosts")
        dma_digest = audit_dma(root, work, bindings, json.loads(initial), run, env["SYLC"])
        for rf in ("0", "1"):
            run(*PYTHON, work / "tests/ooo/extension_test.py", "--root", bindings,
                "--rf", rf, "--out", root / f"extension-C-{rf}")
        for enabled in (True, False):
            out = root / f"system-C-{enabled}"
            run(*PYTHON, "tests/system/system_test.py", "--lab", work, "--bindings", bindings,
                "--out", out, *([] if enabled else ["--no-add4"]), cwd=work)
            for host in ("v11", "p"):
                result = json.loads((out / host / "result.json").read_bytes())
                require(result["dma_binding_sha256"] == dma_digest,
                        f"{host} used a different DMA binding")
                run(*PYTHON, "tests/system/replay_test.py", out / host, "--inject",
                    "--out", root / f"replay-C-{enabled}-{host}", cwd=work)
            if enabled:
                run(*PYTHON, "tests/system/binding_test.py", out / "v11", "--lab", work,
                    "--bindings", bindings, "--out", root / "dma-fault", cwd=work)
                check_dma_fault(out / "v11", root / "dma-fault/detected.json", dma_digest)
        require(hashlib.sha256((bindings / "bindings/d.syl").read_bytes()).hexdigest()
                == dma_digest, "system tests changed the DMA binding")
    run(*installer, "verify", sdk)
    require(lock.read_bytes() == initial, "SDK lock changed")
    (root / "sdk.json").write_text(json.dumps(dict(archive_sha256=args.sha256,
        lock_sha256=hashlib.sha256(initial).hexdigest(), system=args.system, changed=[])) + "\n")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archive", type=Path)
    parser.add_argument("--sha256", required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--system", action="store_true")
    parser.add_argument("--only", choices=("C",))
    check(parser.parse_args())
