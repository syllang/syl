"""Exercise an external installation from a pinned archive, using no checkout tools."""
import argparse
import hashlib
import json
from pathlib import Path
import subprocess
import sys

INSTALL = Path(__file__).resolve().parents[2] / "tools/distribution/install.py"
PYTHON = [sys.executable, "-IB"]
HOSTS = {"V0": "cores/inorder/v0.syl", "P0": "cores/ooo/p0.syl", "D": "bindings/d.syl"}


def require(ok, message):
    if not ok:
        raise AssertionError(message)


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
    env.update(SYLC=str(sdk / "bin/sylc-c"), CPU_LAB=str(work))
    for name in ("cores", "packages", "dma"):
        require((work / name).resolve() == sdk / "cpu-lab" / name, name)
    for host, source in HOSTS.items():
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
    if args.system:
        bindings = work / "profiles/c"
        for enabled in (True, False):
            out = root / f"system-C-{enabled}"
            run(*PYTHON, "tests/system/system_test.py", "--lab", work, "--bindings", bindings,
                "--out", out, *([] if enabled else ["--no-add4"]), cwd=work)
            for host in ("v11", "p"):
                run(*PYTHON, "tests/system/replay_test.py", out / host, "--inject",
                    "--out", root / f"replay-C-{enabled}-{host}", cwd=work)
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
