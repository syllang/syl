#!/usr/bin/env python3
"""Copy only the registered V0 dependency roots from existing matrix workspaces."""

import argparse
from pathlib import Path
import shutil

from meter import digest, files, write_json


V0 = {
    "bindings/v0.syl",
    "cores/inorder/prefix.syl",
    "cores/inorder/v0.syl",
    "extensions/fx.syl",
    "packages/mul/killable_mul_lo.syl",
}
EXCLUDED = {
    "cores/inorder/hazard.syl",
    "cores/inorder/v11.syl",
    "extensions/add4_pair.syl",
    "extensions/tagged_cfu.syl",
}


def stage(source, output, spec):
    report = {"spec_sha256": digest(spec), "variants": {}}
    output.mkdir()
    shutil.copyfile(spec, output / "shared-extension.json")
    for variant in ("A", "B", "C"):
        old, new = source / variant, output / variant
        inputs = files(old, ["."])
        expected = V0 | ({"top.syl"} if variant == "B" else set())
        actual = {name for name in inputs if name.endswith(".syl")}
        if not expected <= actual or actual - expected - EXCLUDED:
            raise ValueError(f"{variant}: unexpected V0 root set {sorted(actual ^ expected)}")
        removed = actual - expected
        if variant == "B" and removed:
            raise ValueError("generated B V0 root already must be a complete closure")
        new.mkdir()
        for relative in sorted(inputs.keys() - removed):
            dest = new / relative
            dest.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(old / relative, dest)
        copied = files(new, ["."])
        if copied != {key: value for key, value in inputs.items() if key not in removed}:
            raise ValueError(f"{variant}: source bytes changed while creating the fixture")
        report["variants"][variant] = {
            "source": str(old), "copied": copied, "removed": {name: inputs[name] for name in sorted(removed)},
        }
    shared = {r["copied"]["extensions/fx.syl"] for r in report["variants"].values()}
    if len(shared) != 1:
        raise ValueError("V0 workspaces disagree on the editable extension source")
    write_json(output / "fixture.json", report)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("source", "output", "spec"):
        parser.add_argument("--" + name, type=Path, required=True)
    opts = parser.parse_args()
    stage(opts.source.resolve(), opts.output.resolve(), opts.spec.resolve())
