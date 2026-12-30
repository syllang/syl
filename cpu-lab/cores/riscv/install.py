"""Build a separate package root with external V1 front-end implementations."""
from argparse import ArgumentParser
from pathlib import Path
import shutil

CORE = Path("cores/riscv")
SOURCES = [
    CORE/name for name in ("v1.syl", "scheduler.syl", "fetch.syl", "execute.syl", "compressed.syl")
] + [
    Path(name) for name in ("cores/inorder/prefix.syl", "cores/inorder/hazard.syl",
                            "extensions/fx.syl", "packages/mul/killable_mul_lo.syl")
]


def install(lab, bindings, out):
    if out.exists() and any(out.iterdir()):
        raise ValueError("output must be a new or empty directory")
    if not bindings.is_dir():
        raise ValueError(f"missing bindings directory {bindings}")
    files = {path: lab/path for path in SOURCES}
    choices = {"predictor.syl", "source.syl", "extension.syl"}
    selected = {p.name for p in bindings.glob("*.syl")}
    if not selected or selected-choices:
        raise ValueError(f"expected predictor.syl, source.syl or extension.syl, got {sorted(selected)}")
    for name in sorted(choices):
        dest = CORE/"bindings"/name
        files[dest] = bindings/name if name in selected else lab/dest
    for dest, source in files.items():
        if not source.is_file():
            raise ValueError(f"missing dependency {source}")
    for dest, source in files.items():
        (out/dest).parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(source, out/dest)


if __name__ == "__main__":
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("--lab", type=Path, default=Path(__file__).resolve().parents[2])
    parser.add_argument("--bindings", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    install(args.lab, args.bindings, args.out)
