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
PROFILE = "profiles/c"
SHARED = ("cores", "packages", "dma")
DEBUG = ("tools/debug", "events")
VALIDATION = ("tools/matrix", "tests/matrix", "tests/dma",
              "tests/oracle", "events", "tests/native", "tests/cbind")
PRODUCTS = ("tests/parallax", "tests/riscv", "tests/privileged")
# Require complete workflows when building a new product archive. Older
# installations remain verifiable against their own file lists.
PRODUCT_FILES = (
    "tests/parallax/package/profile_test.toml", "tests/parallax/tag_test.sv",
    "cores/riscv/install.py", "cores/riscv/lane_check.py", "cores/riscv/checks/lanes.syl",
    "cores/riscv/bindings/extension.syl", "cores/riscv/bindings/predictor.syl",
    "cores/riscv/bindings/source.syl", "cores/riscv/README.md",
    *(f"tests/riscv/example/test_{role}.syl" for role in ("policy", "predictor", "source")),
    "tests/riscv/test_v1.py", "tests/riscv/test_install.py", "tests/riscv/test_policy.py",
    "tests/riscv/test_geometry.py", "tests/riscv/test_geometry.sv",
    "tests/riscv/test_lane_check.py", "tests/riscv/test_program.S", "tests/riscv/test_device.sv",
    "tests/riscv/bindings/test_predictor.syl", "tests/riscv/bindings/test_source.syl",
    "cores/privileged/install_policy.py", "cores/privileged/installed.syl.in",
    "cores/privileged/EXTENSIONS.md", "tests/privileged/example/test_policy.syl",
    "tests/privileged/test_install.py", "tests/privileged/test_stream.py",
    "tests/privileged/test_doorbell.py", "tests/privileged/test_doorbell.S",
    "tests/privileged/test_system.sv", "tests/privileged/test_policy_run.py",
    "tests/privileged/example/test_effect.syl", "tests/privileged/example/test_effect.S",
    "tests/privileged/test_effect.py",
)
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


def check_sources(lab):
    for name in (*REQUIRED, f"{PROFILE}/install.py"):
        require((lab / name).is_file(), f"missing {name}")
    for unit in ("v0", "p0", "d"):
        path = lab / PROFILE / f"bindings/{unit}.syl"
        require(path.is_file(), f"missing {path}")


def pack(args):
    lab = args.lab.resolve()
    check_sources(lab)
    files = {"install.py": HERE, "README.md": HERE.with_name("README.md"),
             "bin/sylc-c": args.sylc_c}
    if args.lsp:
        files["bin/syl_lsp"] = args.lsp
    trees = [*SHARED, "extensions", PROFILE]
    if args.validation:
        trees.extend(VALIDATION)
    if args.products:
        trees.extend(PRODUCTS)
        require((lab / "profiles/c/bindings/extra.syl").is_file(), "missing native P extension")
        for name in PRODUCTS:
            require((lab / "cores" / Path(name).name).is_dir(), f"missing core for {name}")
    if args.debug:
        trees.extend(DEBUG)
    if args.system:
        trees.extend(SYSTEM)
        helpers = ("tools/matrix/sim.py", "tests/ooo/extension_test.py",
                   "tests/ooo/recovery_test.py", "tests/ooo/pin_test.py",
                   "tests/system/binding_test.py",
                   "tests/native/system_test.py", "tests/native/products_test.py")
        for name in helpers:
            require((lab / name).is_file(), f"missing system dependency {name}")
            require(not (lab / name).is_symlink(), f"bad source {name}")
            files["cpu-lab/" + name] = lab / name
        for name in ("cores/ooo/p.syl", "cores/inorder/v11.syl", "cores/lsu/lsu.syl",
                     "profiles/c/system/p.syl", "profiles/c/bindings/extra.syl",
                     "profiles/c/bindings/v11.syl", "cores/inorder/reserved.syl",
                     "packages/storage/rf.syl", "soc/system/system.sv"):
            require((lab / name).is_file(), f"missing system dependency {name}")
    for tree in sorted(set(trees)):
        require((lab / tree).is_dir(), f"missing {tree}")
        for src in (lab / tree).rglob("*"):
            if set(src.relative_to(lab / tree).parts) & {"target", "__pycache__", "build"}:
                continue
            if src.suffix in {".syl", ".toml", ".lock", ".py", ".md",
                              ".sv", ".vim", ".rs", ".S", ".c", ".h", ".ld", ".json", ".in"}:
                require(src.is_file() and not src.is_symlink(), f"bad source {src}")
                files[f"cpu-lab/{src.relative_to(lab)}"] = src

    if args.products:
        for name in PRODUCT_FILES:
            require(f"cpu-lab/{name}" in files, f"missing product dependency {name}")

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
        add("lock.json", (json.dumps({"schema": 1, "variants": "C", "files": lock}, indent=2) + "\n").encode())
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
    require(lock["variants"] == "C", "wrong archive selection")
    require((root / "bin/sylc-c").is_file(), "missing native compiler")
    for item in ("bin/syl-assembly", "bin/sylc", "bin/syl_lsp-base",
                 "cpu-lab/tools/assembly", "cpu-lab/tests/assembly", "cpu-lab/profiles/b", "cpu-lab/manual"):
        require(not (root / item).exists(), f"unexpected SDK entry {item}")
    check_sources(root / "cpu-lab")


def install(args):
    raw = args.archive.read_bytes()
    require(digest(raw) == args.sha256, "archive checksum mismatch")
    with tarfile.open(fileobj=io.BytesIO(raw), mode="r:gz") as package:
        selection = json.load(package.extractfile("lock.json"))["variants"]
        require(selection == "C", "wrong archive selection")
    prefix = args.prefix.absolute()
    prefix.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=prefix.parent) as scratch:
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
        for path in stage.rglob("*"):
            if path.is_dir():
                path.chmod(0o555)
        stage.chmod(0o555)
        verify(stage)
        # Reserve a fresh name only after the entire archive passed verification.
        # Moving a directory across parents updates its .. entry.
        stage.chmod(0o755)
        prefix.mkdir()
        stage.replace(prefix)
        prefix.chmod(0o555)


def init(args):
    sdk = HERE.parent
    verify(sdk)
    require(args.variant == "C", "candidate not installed")
    lab = sdk / "cpu-lab"
    args.work.mkdir(parents=True)
    links = SHARED + DEBUG + SYSTEM + PRODUCTS + ("tools/matrix", "tests/ooo", "tests/native")
    for name in sorted(set(links)):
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
    for name in ("extensions", PROFILE):
        # copytree would also copy read-only directory modes.
        for src in (lab / name).rglob("*"):
            if src.is_file():
                dst = args.work / src.relative_to(lab)
                dst.parent.mkdir(parents=True, exist_ok=True)
                shutil.copyfile(src, dst)


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    commands = cli.add_subparsers(required=True)
    p = commands.add_parser("pack", allow_abbrev=False)
    for name in ("lab", "sylc-c", "out", "lsp"):
        p.add_argument("--" + name, type=Path, required=name in {"lab", "out", "sylc-c"})
    p.add_argument("--debug", action="store_true", help="include tools/debug and events")
    p.add_argument("--system", action="store_true")
    p.add_argument("--validation", action="store_true")
    p.add_argument("--products", action="store_true")
    p.add_argument("--only", choices=("C",))
    p.set_defaults(run=pack)
    p = commands.add_parser("install")
    p.add_argument("archive", type=Path)
    p.add_argument("--sha256", required=True)
    p.add_argument("--prefix", type=Path, required=True)
    p.add_argument("--only", choices=("C",))
    p.set_defaults(run=install)
    p = commands.add_parser("verify")
    p.add_argument("prefix", type=Path)
    p.set_defaults(run=lambda args: verify(args.prefix))
    p = commands.add_parser("init")
    p.add_argument("variant", choices=("A", "B", "C"))
    p.add_argument("work", type=Path)
    p.set_defaults(run=init)
    args = cli.parse_args()
    args.run(args)


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, KeyError, tarfile.TarError) as error:
        raise SystemExit(str(error))
