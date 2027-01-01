"""Verify direct CLI imports from an initialized project with read-only SDK links."""
import argparse
import hashlib
import json
from pathlib import Path
import subprocess
import sys


def check(sdk, project, out, system):
    lock = json.loads((sdk / "lock.json").read_bytes())["files"]
    for directory in ("cores", "packages", "dma"):
        link = project / directory
        if not link.is_symlink() or link.resolve() != sdk / "cpu-lab" / directory:
            raise AssertionError(f"expected a link to the installed {directory}")
    hosts = {
        "V0": ("cores/inorder/v0.syl", ["v0"]),
        "P0": ("cores/ooo/p0.syl", ["p0"]),
        "DmaTop": ("profiles/c/bindings/d.syl", ["d"]),
    }
    if system:
        hosts.update(V11=("cores/inorder/v11.syl", ["v0", "v11"]),
                     P=("cores/ooo/p.syl", ["p0", "extra"]))
    out.mkdir(parents=True)
    for host, (source, bindings) in hosts.items():
        record = out / f"{host}.json"
        flags = ["--package-root", ".", "--package-root", "profiles/c", source, "--top", host]
        subprocess.run([sdk / "bin/sylc-c", "instance", *flags, "--out", record],
                       cwd=project, check=True)
        inputs = json.loads(record.read_bytes())["inputs"]
        expected = {source, *(f"profiles/c/bindings/{name}.syl" for name in bindings)}
        if system and host == "V11":
            expected.add("cores/inorder/reserved.syl")
        for path in expected:
            # Instance v1 can shorten files outside the project to their basename.
            label = Path(path).name if path.startswith("cores/") else path
            hits = [item["sha256"] for item in inputs if item["kind"] == "source"
                    and item["path"] in (path, label)]
            actual = hashlib.sha256((project / path).read_bytes()).hexdigest()
            if hits != [actual] or lock[f"cpu-lab/{path}"] != actual:
                raise AssertionError(f"wrong direct input for {host}: {path}")
        print(host, "direct imports passed")
    subprocess.run([sys.executable, "-IB", sdk / "install.py", "verify", sdk], check=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("sdk", type=Path)
    parser.add_argument("project", type=Path)
    parser.add_argument("out", type=Path)
    parser.add_argument("--system", action="store_true")
    args = parser.parse_args()
    check(args.sdk.resolve(), args.project.resolve(), args.out.resolve(), args.system)
