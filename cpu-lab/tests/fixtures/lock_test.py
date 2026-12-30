#!/usr/bin/env python3
"""Verify the frozen source and generated-input identities available on disk."""

import argparse
import hashlib
import json
import subprocess
from pathlib import Path

LAB = Path(__file__).resolve().parents[2]


def compare(name, actual, expected):
    if actual != expected:
        raise SystemExit(f"{name}: expected {expected}, got {actual}")


def git(root, revision):
    return subprocess.check_output(
        ["git", "-C", str(root), "rev-parse", "--verify", revision], text=True
    ).strip()


def sha(data):
    return hashlib.sha256(data).hexdigest()


def assets(root, files):
    for relative, expected in files.items():
        value = (root / relative).read_bytes()
        if relative.endswith(".v"):
            value = value.replace(b"\r\n", b"\n")
        compare(relative, sha(value), expected)


def syl(root, repo, lock):
    for prefix in ("", "scope_"):
        commit = lock[f"{prefix}commit"]
        compare(f"Syl {prefix}commit", git(repo, commit), commit)
        compare(f"Syl {prefix}tree", git(repo, f"{commit}^{{tree}}"), lock[f"{prefix}tree"])
    assets(root, lock["deps"])


def limi(root, lock):
    if (root / ".git").exists():
        compare("limi commit", git(root, "HEAD"), lock["commit"])
        compare("limi tree", git(root, "HEAD^{tree}"), lock["tree"])
    assets(root, lock["assets_sha256"])


def vexii(root, lock):
    repos = {"VexiiRiscv": root, **{name: root / name for name in lock["submodules"]}}
    commits = {"VexiiRiscv": lock["commit"], **lock["submodules"]}
    for name, repo in repos.items():
        if not (repo / ".git").exists():
            raise SystemExit(f"Git checkout missing for {name} under {root}")
        compare(name, git(repo, "HEAD"), commits[name])
    compare("VexiiRiscv tree", git(root, "HEAD^{tree}"), lock["tree"])


def s0(root, lock):
    names = sorted(path.relative_to(root).as_posix() for path in root.rglob("*.bin"))
    compare("S0 image count", len(names), lock["image_count"])
    manifest = "".join(f"{sha((root / name).read_bytes())}  ./{name}\n" for name in names)
    compare("S0 aggregate image manifest", sha(manifest.encode("ascii")),
            lock["images_sha256_manifest"])
    assets(root, {f"{name}/firmware.hex": digest for name, digest in lock["boot_hex"].items()})


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--syl-repo", type=Path, default=LAB.parent,
                        help="Git metadata checkout if running from an exported archive")
    parser.add_argument("--limi", type=Path, help="pinned limi checkout or source archive")
    parser.add_argument("--limi-scala", type=Path, help="regenerated Parallax Scala output")
    parser.add_argument("--vexii", type=Path, help="pinned VexiiRiscv checkout with submodules")
    parser.add_argument("--vexii-out", type=Path, help="generated VexiiRiscv reference outputs")
    parser.add_argument("--s0", type=Path, help="S0 --waves output directory")
    parser.add_argument("--s3", type=Path, help="S3 output directory")
    args = parser.parse_args()
    locks = json.loads((LAB / "fixtures/baseline.lock.json").read_text(encoding="ascii"))
    syl(LAB.parent, args.syl_repo, locks["syl"])
    if args.limi:
        limi(args.limi, locks["limi"])
    if args.limi_scala:
        assets(args.limi_scala, locks["limi"]["p_scala"]["output_assets_sha256"])
    if args.vexii:
        vexii(args.vexii, locks["vexii"])
    if args.vexii_out:
        assets(args.vexii_out, locks["vexii"]["reference_outputs_sha256"])
    if args.s0:
        s0(args.s0, locks["syl"]["s0"])
    if args.s3:
        assets(args.s3, {f"{name}.bin": digest for name, digest in locks["s3_images_sha256"].items()})
    checked = [name for name in ("limi", "limi_scala", "vexii", "vexii_out", "s0", "s3") if getattr(args, name)]
    print("PASS baseline.lock.json (" + ", ".join(["syl", *checked]) + ")")
