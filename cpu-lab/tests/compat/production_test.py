"""Rebuild and audit a single-route SDK using only the supplied release tree and tools."""
import argparse
import hashlib
import io
import json
from pathlib import Path
import shutil
import subprocess
import sys
import tarfile
import tempfile

HERE = Path(__file__).resolve().parent
PYTHON = [sys.executable, "-IB"]


def digest(file):
    return hashlib.sha256(file.read_bytes()).hexdigest()


def contaminate(archive, altered):
    # Include a foreign profile in an otherwise correctly hashed native package.
    path = "cpu-lab/profiles/b/unselected.txt"
    data = b"unexpected route"
    with tarfile.open(archive, "r:gz") as src, tarfile.open(altered, "w:gz", compresslevel=1) as dest:
        for member in src:
            file = src.extractfile(member)
            if member.name == "lock.json":
                lock = json.load(file)
                lock["files"][path] = hashlib.sha256(data).hexdigest()
                content = json.dumps(lock).encode()
                member.size = len(content)
                file = io.BytesIO(content)
            dest.addfile(member, file)
        extra = tarfile.TarInfo(path)
        extra.size = len(data)
        dest.addfile(extra, io.BytesIO(data))


def execute(args):
    lab = args.lab.resolve()
    out = args.out.resolve()
    out.mkdir(parents=True)
    foreign = ["profiles/b", "tools/assembly", "tests/assembly"]
    for path in foreign:
        if (lab / path).exists():
            raise ValueError(f"production review needs a clean tree, found {path}")
    installer = [*PYTHON, lab / "tools/distribution/install.py"]
    flags = ["--system", "--debug"]
    if args.products:
        flags.append("--products")
    tools = ["--sylc-c", args.compiler, "--lsp", args.lsp]

    def run(name, command, reject=None):
        with (out / "commands.jsonl").open("a") as stream:
            print(json.dumps(dict(name=name, argv=list(map(str, command)), reject=reject)), file=stream)
        with (out / f"{name}.log").open("w") as log:
            proc = subprocess.run(command, stdout=log, stderr=subprocess.STDOUT)
        if reject:
            if proc.returncode <= 0 or reject not in (out / f"{name}.log").read_text():
                raise AssertionError(f"{name}: expected {reject}")
        else:
            proc.check_returncode()

    sdk = out / "release.tar.gz"
    pack = [*installer, "pack", "--lab", lab, *tools, *flags, "--out", sdk]
    run("missing-compiler", [arg for arg in pack if arg not in ("--sylc-c", args.compiler)],
        "required: --sylc-c")
    pack.extend(["--only", args.only])
    run("wrong-route", [*pack[:-1], "B"], "invalid choice")
    run("wrong-tools", [*pack, "--assembly", args.compiler], "unrecognized arguments")
    if sdk.exists():
        raise AssertionError("invalid selection published a package")
    run("pack", pack)
    sha = digest(sdk)
    if (out / "pack.log").read_text().strip() != sha:
        raise AssertionError("incorrect archive hash")
    altered = out / "mixed.tar.gz"
    contaminate(sdk, altered)
    failed = out / "rejected"
    run("mixed", [*installer, "install", altered, "--sha256", digest(altered),
                  "--prefix", failed], "unexpected SDK entry")
    if failed.exists():
        raise AssertionError("mixed archive published before verification")
    installed = out / "external"
    run("system", [*PYTHON, HERE / "distribution_test.py", sdk, "--only", args.only,
                   "--sha256", sha, "--out", installed, "--system"])
    prefix = installed / "sdk"
    lock = prefix / "lock.json"
    baseline = digest(lock)
    if args.products:
        # Work only on a disposable copy of the shipped sources.
        with tempfile.TemporaryDirectory() as tmp:
            source = Path(tmp) / "cpu-lab"
            shutil.copytree(prefix / "cpu-lab", source, copy_function=shutil.copyfile)
            partial = Path(tmp) / "partial.tar.gz"
            for path in ("tests/riscv/example/test_policy.syl",
                         "tests/privileged/test_install.py",
                         "tests/privileged/example/test_effect.S"):
                missing = source / path
                missing.parent.chmod(0o755)
                missing.unlink()
                run(f"missing-{missing.name}", [*installer, "pack", "--lab", source,
                    *tools, "--products", "--out", partial], f"missing product dependency {path}")
                if partial.exists():
                    raise AssertionError("incomplete product archive published")
                shutil.copyfile(prefix / "cpu-lab" / path, missing)
        run("products", ["bash", HERE / "products_test.sh", prefix, args.only, out / "products"])
    run("verify", [*PYTHON, prefix / "install.py", "verify", prefix])
    if baseline != digest(lock):
        raise AssertionError("product tests changed the lock")
    # Prove the verifier checks contents as well as mode bits on a disposable copy.
    changed = out / "changed"
    shutil.copytree(prefix, changed)
    source = changed / "cpu-lab/cores/inorder/v11.syl"
    source.chmod(0o644)
    with source.open("a") as handle:
        handle.write("\n// altered installed core\n")
    source.chmod(0o444)
    run("modified-core", [*installer, "verify", changed], "SDK differs from lock")
    receipt = dict(route=args.only, archive=sha, lock=baseline, products=args.products,
                   compiler=digest(args.compiler), lsp=digest(args.lsp), changed=[])
    (out / "passed.json").write_text(json.dumps(receipt, indent=2) + "\n")


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("--lab", type=Path, default=HERE.parents[1])
    cli.add_argument("--only", choices=("C",), required=True)
    cli.add_argument("--compiler", type=Path, required=True)
    cli.add_argument("--lsp", type=Path, required=True)
    cli.add_argument("--out", type=Path, required=True)
    cli.add_argument("--products", action="store_true")
    execute(cli.parse_args())
