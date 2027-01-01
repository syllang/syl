"""Build a separate package root with external V1 front-end implementations."""
from argparse import ArgumentParser
import json
from pathlib import Path
import shutil
import sys
import tempfile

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
    if "policy.syl" in selected:
        policy = bindings/"policy.syl"
        if policy.is_symlink() or not policy.is_file():
            raise ValueError(f"expected a regular policy.syl file in {bindings}")
        files[CORE/"bindings"/policy.name] = policy
        selected.remove(policy.name)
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


def main():
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("--lab", type=Path, default=Path(__file__).resolve().parents[2])
    parser.add_argument("--bindings", type=Path)
    parser.add_argument("--out", type=Path)
    parser.add_argument("--check-installed", type=Path, metavar="PACKAGE_ROOT")
    parser.add_argument("--param", action="append", default=[], metavar="KEY=VALUE",
                        help="check a concrete binding with X, ADD4 and DUAL (all required)")
    args = parser.parse_args()
    if args.check_installed is None and (not args.bindings or not args.out):
        parser.error("provide --bindings and --out, or --check-installed PACKAGE_ROOT")
    if args.check_installed and (args.bindings or args.out):
        parser.error("--check-installed reads an existing package without installing")
    if args.check_installed is None and not args.param:
        install(args.lab, args.bindings, args.out)
        print("V1_UNCHECKED: installed source only. Supply --param X, ADD4 and DUAL "
              "to check integer lane semantics.", file=sys.stderr)
        return

    # Source-only users have no tool dependencies. Only publish a requested
    # checked installation after the staged package passes its obligations.
    import runpy
    checker = runpy.run_path(str(Path(__file__).with_name("lane_check.py")))
    profile = {}
    for item in args.param:
        key, sep, value = item.partition("=")
        if not sep or key not in checker["PARAMETERS"] or key in profile:
            parser.error(f"V1_CONFIG unknown or duplicate parameter {item}")
        profile[key] = value
    checker["settings"](profile)
    if args.check_installed:
        print(json.dumps(checker["verify"](args.check_installed, profile)))
        return
    if args.out.exists() and any(args.out.iterdir()):
        parser.error("output must be a new or empty directory")
    with tempfile.TemporaryDirectory() as directory:
        stage = Path(directory)
        install(args.lab, args.bindings, stage)
        print(f"Checking {args.bindings} against {args.lab}", file=sys.stderr)
        report = checker["verify"](stage, profile)
        shutil.copytree(stage, args.out, dirs_exist_ok=True)
        report["binding"] = str(args.out.resolve()/CORE/"bindings/extension.syl")
        print(json.dumps(report))


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError) as error:
        raise SystemExit(str(error)) from error
