"""Install either or both public fetch bindings and observe actual CPU effects."""
from argparse import ArgumentParser
from pathlib import Path
import json
import shutil
import subprocess
import sys
import tempfile
import test_v1 as v1


def main(out, seed):
    out.mkdir(parents=True, exist_ok=True)
    lab = v1.LAB
    installer = v1.HERE.parents[1]/"cores/riscv/install.py"
    variants = dict(default=[], predictor=["predictor"], source=["source"],
                    both=["predictor", "source"])
    rows = {}
    for name, roles in variants.items():
        folder = out/name
        if roles:
            custom = folder/"bindings"
            custom.mkdir(parents=True)
            for role in roles:
                shutil.copyfile(v1.HERE/f"bindings/test_{role}.syl", custom/f"{role}.syl")
            v1.LAB = folder/"pkg"
            subprocess.run([sys.executable, "-B", installer, "--lab", lab,
                            "--bindings", custom, "--out", v1.LAB], check=True)
            for path in (lab/"cores/riscv").glob("*.syl"):
                assert path.read_bytes() == (v1.LAB/"cores/riscv"/path.name).read_bytes()
        else:
            folder.mkdir()
        rows[name] = {}
        for width in [32, 64]:
            cfg = v1.params(width, True, True, True, True, True, True)
            stats = v1.check(folder/str(width), cfg, seed, architecture_only=True)
            rows[name][width] = stats
            print(name, stats, flush=True)
    for width in [32, 64]:
        for a, b in [("default", "predictor"), ("source", "both")]:
            assert rows[a][width]["predictions"] < rows[b][width]["predictions"]
        for a, b in [("default", "source"), ("predictor", "both")]:
            assert rows[a][width]["fetches"] < rows[b][width]["fetches"]
    (out/"results.json").write_text(json.dumps(rows, indent=2)+"\n")


if __name__ == "__main__":
    parser = ArgumentParser()
    parser.add_argument("--out", type=Path)
    parser.add_argument("--seed", type=int, default=20261230)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as tmp:
        main((args.out or Path(tmp)).resolve(), args.seed)
