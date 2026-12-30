#!/usr/bin/env python3
"""Make and install an offline CPU lab SDK using Python 3.10+."""
import argparse
import gzip
import hashlib
import io
import json
from pathlib import Path
import shutil
import tarfile
import tempfile

HERE = Path(__file__).resolve()
CANDIDATES = {"A": "manual", "B": "profiles/b", "C": "profiles/c"}
SHARED = ("cores", "packages", "dma")
DEBUG = ("tools/debug", "events")
VALIDATION = ("tools/matrix", "tests/matrix", "tests/manual", "tests/dma",
              "tests/oracle", "events", "tests/assembly", "tests/native", "tests/cbind")
PRODUCTS = ("tests/parallax", "tests/riscv", "tests/privileged")
SYSTEM = ("interconnect", "soc/system", "events", "tests/oracle", "tests/system")
REQUIRED = ("cores/inorder/v0.syl", "cores/inorder/prefix.syl", "cores/ooo/p0.syl",
            "extensions/fx.syl", "packages/mul/killable_mul_lo.syl", "dma/dma.syl",
            "cores/ooo/base.syl")


def require(ok, message):
    if not ok:
        raise ValueError(message)


def digest(data):
    return hashlib.sha256(data).hexdigest()


def mode(name):
    return 0o555 if name.startswith("bin/") else 0o444


def check_sources(lab, variants):
    for name in REQUIRED:
        require((lab / name).is_file(), f"missing {name}")
    if "C" in variants:
        require((lab / "profiles/c/install.py").is_file(), "missing C installer")
    for name in ("v0", "p0", "dma"):
        for variant in ("A", "C"):
            if variant in variants:
                unit = "d" if name == "dma" else name
                path = lab / CANDIDATES[variant] / f"bindings/{unit}.syl"
                require(path.is_file(), f"missing {path}")
        if "B" in variants:
            profile = lab / "profiles/b" / f"{name}.profile"
            require(profile.is_file(), f"missing {profile}")
            lock = json.loads(profile.with_suffix(".lock").read_bytes())
            require(lock["format"] == 1, "unsupported profile lock")
            for group, root in (("sources", lab), ("packages", profile.parent)):
                for key, expected in lock[group].items():
                    path = root / key
                    require(path.resolve().is_relative_to(root.resolve()), f"bad path {key}")
                    require(digest(path.read_bytes()) == expected, f"stale {name}.lock for {key}")


def pack(args):
    lab = args.lab.resolve()
    variants = args.only or "ABC"
    check_sources(lab, variants)
    files = {"install.py": HERE, "README.md": HERE.with_name("README.md")}
    trees = [*SHARED, "extensions", *(CANDIDATES[v] for v in variants)]
    if "B" in variants:
        require(args.sylc and args.assembly, "B needs --sylc and --assembly")
        files.update({"bin/sylc": args.sylc, "bin/syl-assembly": args.assembly})
        trees.append("tools/assembly")
        if args.base_lsp:
            files["bin/syl_lsp-base"] = args.base_lsp
    else:
        require(not any((args.sylc, args.assembly, args.base_lsp)), "unexpected B tools")
    if "C" in variants:
        require(args.sylc_c, "C needs --sylc-c")
        files["bin/sylc-c"] = args.sylc_c
        if args.lsp:
            files["bin/syl_lsp"] = args.lsp
    else:
        require(not (args.sylc_c or args.lsp), "unexpected C tools")
    if args.validation:
        require(not args.only, "matrix requires all candidates")
        trees.extend(VALIDATION)
    if args.products:
        trees.extend(PRODUCTS)
        for name in PRODUCTS:
            require((lab / "cores" / Path(name).name).is_dir(), f"missing core for {name}")
    if args.debug:
        trees.extend(DEBUG)
    if args.system:
        trees.extend(SYSTEM)
        for name in ("cores/ooo/p.syl", "cores/inorder/v11.syl", "cores/lsu/lsu.syl",
                     "packages/storage/rf.syl", "soc/system/system.sv"):
            require((lab / name).is_file(), f"missing system dependency {name}")
    for tree in sorted(set(trees)):
        require((lab / tree).is_dir(), f"missing {tree}")
        for src in (lab / tree).rglob("*"):
            if set(src.relative_to(lab / tree).parts) & {"target", "__pycache__", "build"}:
                continue
            if src.suffix in {".syl", ".toml", ".lock", ".pkg", ".profile", ".py", ".md",
                              ".sv", ".vim", ".rs", ".S", ".c", ".h", ".ld", ".json", ".in"}:
                require(src.is_file() and not src.is_symlink(), f"bad source {src}")
                files[f"cpu-lab/{src.relative_to(lab)}"] = src

    lock = {}
    with args.out.open("xb") as dest, gzip.GzipFile(
            filename="", mode="wb", fileobj=dest, mtime=0, compresslevel=2) as compressed, \
            tarfile.open(mode="w|", fileobj=compressed) as package:
        def add(name, data):
            entry = tarfile.TarInfo(name)
            entry.size = len(data)
            entry.mode = mode(name)
            package.addfile(entry, io.BytesIO(data))

        for name, path in sorted(files.items()):
            data = path.read_bytes()
            lock[name] = digest(data)
            add(name, data)
        add("lock.json", (json.dumps({"schema": 1, "variants": variants, "files": lock}, indent=2) + "\n").encode())
    print(digest(args.out.read_bytes()))


def verify(root):
    lock = json.loads((root / "lock.json").read_bytes())
    require(lock["schema"] == 1, "unsupported lock")
    found = {}
    dirs = {root}
    for path in root.rglob("*"):
        require(not path.is_symlink(), f"unexpected link {path}")
        if path.is_dir():
            dirs.add(path)
            continue
        name = path.relative_to(root).as_posix()
        require(path.is_file() and path.stat().st_mode & 0o777 == mode(name),
                f"bad type or permissions {name}")
        if name != "lock.json":
            found[name] = digest(path.read_bytes())
    for path in dirs:
        require(path.stat().st_mode & 0o777 == 0o555, f"writable or inaccessible {path}")
    changed = sorted(k for k in found.keys() | lock["files"].keys()
                     if lock["files"].get(k) != found.get(k))
    require(not changed, f"SDK differs from lock: {changed}")
    variants = lock["variants"]
    require(variants in ("ABC", "B", "C"), "bad selection")
    for key, name in CANDIDATES.items():
        require((root / "cpu-lab" / name).exists() == (key in variants), name)
    for name, key in (("sylc", "B"), ("syl-assembly", "B"), ("sylc-c", "C")):
        require((root / "bin" / name).exists() == (key in variants), name)
    check_sources(root / "cpu-lab", variants)
    return variants


def install(args):
    raw = args.archive.read_bytes()
    require(digest(raw) == args.sha256, "archive checksum mismatch")
    if args.only:
        with tarfile.open(fileobj=io.BytesIO(raw), mode="r:gz") as package:
            selection = json.load(package.extractfile("lock.json"))["variants"]
            require(selection == args.only, "wrong archive selection")
    prefix = args.prefix.absolute()
    prefix.mkdir(parents=True)
    with tempfile.TemporaryDirectory(dir=prefix) as scratch:
        stage = Path(scratch) / "sdk"
        stage.mkdir()
        with tarfile.open(fileobj=io.BytesIO(raw), mode="r:gz") as package:
            for entry in package:
                path = Path(entry.name)
                require(entry.isfile() and not path.is_absolute() and ".." not in path.parts,
                        f"invalid archive member {path}")
                target = stage / path
                target.parent.mkdir(parents=True, exist_ok=True)
                with target.open("xb") as dest:
                    shutil.copyfileobj(package.extractfile(entry), dest)
                target.chmod(mode(entry.name))
        for child in stage.iterdir():
            child.rename(prefix / child.name)
    for path in prefix.rglob("*"):
        if path.is_dir():
            path.chmod(0o555)
    prefix.chmod(0o555)
    verify(prefix)


def init(args):
    sdk = HERE.parent
    require(args.variant in verify(sdk), "candidate not installed")
    lab = sdk / "cpu-lab"
    args.work.mkdir(parents=True)
    for name in sorted(set(SHARED + DEBUG + SYSTEM + PRODUCTS + ("tools/assembly",))):
        if (lab / name).is_dir():
            target = args.work / name
            target.parent.mkdir(parents=True, exist_ok=True)
            target.symlink_to(lab / name, target_is_directory=True)
    if (lab / "tests/privileged").is_dir():
        for src, dst in (("tests/privileged/example/test_policy.syl", "extensions/policy.syl"),
                         ("cores/riscv/bindings", "bindings"),
                         ("tests/parallax/package", "package")):
            target = args.work / dst
            target.parent.mkdir(parents=True, exist_ok=True)
            if (lab / src).is_dir():
                target.mkdir()
                for source in (lab / src).iterdir():
                    shutil.copyfile(source, target / source.name)
            else:
                shutil.copyfile(lab / src, target)
    for name in ("extensions", CANDIDATES[args.variant]):
        # copytree would also copy read-only directory modes.
        for src in (lab / name).rglob("*"):
            if src.is_file():
                dst = args.work / src.relative_to(lab)
                dst.parent.mkdir(parents=True, exist_ok=True)
                shutil.copyfile(src, dst)


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    commands = cli.add_subparsers(required=True)
    p = commands.add_parser("pack")
    for name in ("lab", "sylc", "sylc-c", "assembly", "out", "lsp"):
        p.add_argument("--" + name, type=Path, required=name in {"lab", "out"})
    p.add_argument("--base-lsp", type=Path)
    p.add_argument("--debug", action="store_true", help="include tools/debug and events")
    p.add_argument("--system", action="store_true")
    p.add_argument("--validation", action="store_true")
    p.add_argument("--products", action="store_true")
    p.add_argument("--only", choices=("B", "C"))
    p.set_defaults(run=pack)
    p = commands.add_parser("install")
    p.add_argument("archive", type=Path)
    p.add_argument("--sha256", required=True)
    p.add_argument("--prefix", type=Path, required=True)
    p.add_argument("--only", choices=("B", "C"))
    p.set_defaults(run=install)
    p = commands.add_parser("verify")
    p.add_argument("prefix", type=Path)
    p.set_defaults(run=lambda args: verify(args.prefix))
    p = commands.add_parser("init")
    p.add_argument("variant", choices=CANDIDATES)
    p.add_argument("work", type=Path)
    p.set_defaults(run=init)
    args = cli.parse_args()
    args.run(args)


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, KeyError, tarfile.TarError) as error:
        raise SystemExit(str(error))
