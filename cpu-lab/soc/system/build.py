"""Build a single-clock system from independently typed processor and board roots."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess

SYSTEM = Path(__file__).resolve().parent
KINDS = ("v0", "p0", "v11", "p")


def sources(lab, bindings, host, add4):
    common = ["--package-root", str(lab), "--package-root", str(bindings)]
    root = lab / "soc" / "system"
    return {
        "SystemHost": [str(root / "host.syl"), "--top", "SystemHost", *common, "--param",
                       f"KIND={KINDS.index(host)}", "--param", f"ADD4={str(add4).lower()}"],
        "BoardIo": [str(root / "io.syl"), "--top", "BoardIo", *common],
    }


def build(lab, flags, out):
    out.mkdir(exist_ok=True, parents=True)
    modules = {}
    for top, args in flags.items():
        target = out / top
        subprocess.run([os.environ.get("SYLC", "sylc"), "emit", *args, "--out-dir", target,
                        "--source-map", out / f"{top}.map.json"], check=True, timeout=180)
        for entry in (target / "filelist.f").read_text().splitlines():
            path = target / entry
            previous = modules.setdefault(path.name, path)
            if previous != path and previous.read_bytes() != path.read_bytes():
                raise ValueError(f"conflicting module definitions {previous} and {path}")
    shutil.copyfile(lab / "soc/system/system.sv", out / "system.sv")
    files = [*modules.values(), out / "system.sv"]
    digest = {str(p.relative_to(out)): hashlib.sha256(p.read_bytes()).hexdigest() for p in files}
    (out / "filelist.f").write_text("".join(f"{k}\n" for k in digest))
    (out / "rtl.json").write_text(json.dumps(digest, indent=2))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--lab", type=Path, default=SYSTEM.parents[1])
    parser.add_argument("--bindings", type=Path)
    parser.add_argument("--host", choices=KINDS, required=True)
    parser.add_argument("--no-add4", action="store_true")
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    lab = args.lab.resolve()
    bindings = (args.bindings or lab / "manual").resolve()
    build(lab, sources(lab, bindings, args.host, not args.no_add4), args.out.resolve())
