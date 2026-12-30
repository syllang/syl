#!/usr/bin/env python3
"""Preserve public W2 source inputs or check the layout after selection."""

import argparse
from contextlib import ExitStack
import hashlib
import json
from pathlib import Path
import re
import subprocess
import tarfile

HOSTS = ("v0", "p0", "d")
BASE = ("Cargo.lock", "rust-toolchain.toml", "crates/sylc/Cargo.toml")
COMMON = (
    *BASE,
    "cpu-lab/cores/inorder/v0.syl",
    "cpu-lab/cores/ooo/p0.syl",
    "cpu-lab/dma/dma.syl",
    "cpu-lab/packages/mul/killable_mul_lo.syl",
    "cpu-lab/tests/oracle/machine_test.py",
    *(f"cpu-lab/manual/bindings/{host}.syl" for host in HOSTS),
)
CANDIDATES = {
    "B": (
        "cpu-lab/tools/assembly/Cargo.lock",
        "cpu-lab/tools/assembly/src/main.rs",
        *(f"cpu-lab/profiles/b/{host}.profile" for host in ("v0", "p0", "dma")),
    ),
    "C": (
        "crates/syl_sema/src/ir/const_mir/assembly/mod.rs",
        "crates/syl_sema/src/tir/assembly.rs",
        "crates/syl_elab/src/assembly.rs",
        "crates/syl_query/src/snapshot/assembly.rs",
        "cpu-lab/profiles/c/install.py",
        *(f"cpu-lab/profiles/c/bindings/{host}.syl" for host in HOSTS),
    ),
}
COMPARISON = (
    "cpu-lab/tools/matrix/run.py",
    "cpu-lab/tools/matrix/mutations.py",
    "cpu-lab/bench/cost.py",
)
RESIDUE = {
    "B": ("cpu-lab/profiles/b", "cpu-lab/tools/assembly", "cpu-lab/tests/assembly"),
    "C": (
        "cpu-lab/profiles/c", "cpu-lab/tests/native", "cpu-lab/tests/cbind",
        "crates/syl_sema/src/ir/const_mir/assembly", "crates/syl_sema/src/tir/assembly",
        "crates/syl_elab/tests/assembly_test.rs", "crates/syl_sema/tests/static_assembly_test.rs",
    ),
}


def audit(root, selected):
    excluded = "C" if selected == "B" else "B"
    issues = []
    for path in (*COMMON, *CANDIDATES[selected]):
        if not (root / path).is_file():
            issues.append(f"missing {path}")
    for path in (*RESIDUE[excluded], *CANDIDATES[excluded]):
        if (root / path).exists() or (root / path).is_symlink():
            issues.append(f"unexpected {path}")
    if issues:
        raise ValueError("\n".join(issues))


def digest(stream):
    stream.seek(0)
    return hashlib.file_digest(stream, "sha256").hexdigest()


def check_archive(archive, name):
    files = {item.name for item in archive if item.isfile()}
    expected = set(BASE if name == "base" else (
        *COMMON, *CANDIDATES["B"], *CANDIDATES["C"], *COMPARISON,
    ))
    if missing := sorted(expected - files):
        raise ValueError(f"{name} source archive lacks {missing}")


def pack(out, base, freeze):
    """Use Git objects only. Ignore local binaries, build output and untracked files."""
    out.mkdir()
    manifest = {}
    for name, revision in (("base", base), ("freeze", freeze)):
        if not re.fullmatch("[a-f0-9]{40}", revision):
            raise ValueError("provide the full commit ID")
        tree = subprocess.check_output(
            ["git", "rev-parse", "--verify", revision + "^{tree}"], text=True
        ).strip()
        path = out / (name + ".tar")
        with path.open("xb") as stream:
            subprocess.run(["git", "archive", "--format=tar", revision + "^{commit}"],
                           stdout=stream, check=True)
        with tarfile.open(path) as archive:
            check_archive(archive, name)
        with path.open("rb") as stream:
            manifest[name] = dict(commit=revision, tree=tree, sha256=digest(stream))
    data = (json.dumps(manifest, indent=2, sort_keys=True) + "\n").encode()
    (out / "sources.json").write_bytes(data)
    print(hashlib.sha256(data).hexdigest())


def restore(source, expected, out):
    data = (source / "sources.json").read_bytes()
    if hashlib.sha256(data).hexdigest() != expected:
        raise ValueError("wrong source manifest")
    manifest = json.loads(data)
    with ExitStack() as resources:
        archives = {}
        for name in ("base", "freeze"):
            stream = resources.enter_context((source / (name + ".tar")).open("rb"))
            if digest(stream) != manifest[name]["sha256"]:
                raise ValueError(f"changed {name} archive")
            stream.seek(0)
            archive = resources.enter_context(tarfile.open(fileobj=stream))
            check_archive(archive, name)
            archives[name] = archive
        out.mkdir()
        for name, archive in archives.items():
            archive.extractall(out / name, filter="data")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    actions = parser.add_subparsers(required=True)
    create = actions.add_parser("pack")
    create.add_argument("--base", required=True)
    create.add_argument("--freeze", required=True)
    create.add_argument("--out", required=True, type=Path)
    create.set_defaults(run=pack)
    replay = actions.add_parser("restore")
    replay.add_argument("--source", required=True, type=Path)
    replay.add_argument("--sha256", dest="expected", required=True)
    replay.add_argument("--out", required=True, type=Path)
    replay.set_defaults(run=restore)
    check = actions.add_parser("audit")
    check.add_argument("--selected", required=True, choices=CANDIDATES)
    check.add_argument("--root", type=Path, default=Path.cwd())
    check.set_defaults(run=audit)
    options = vars(parser.parse_args())
    run = options.pop("run")
    try:
        run(**options)
    except (OSError, ValueError, tarfile.TarError, subprocess.CalledProcessError) as error:
        parser.error(str(error))


if __name__ == "__main__":
    main()
