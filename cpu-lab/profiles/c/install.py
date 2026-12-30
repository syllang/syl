"""Install one independent C project. Only sylc creates hardware or resolves imports."""
import argparse
from hashlib import sha256
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys


HERE = Path(__file__).resolve().parent
PROFILES = {
    "V0": ("cores/inorder/v0.syl", "V0"),
    "P0": ("cores/ooo/p0.syl", "P0"),
    "D": ("bindings/d.syl", "DmaTop"),
    "V11": ("cores/inorder/v11.syl", "V11"),
    "P": ("system/p.syl", "PInstalled"),
}


def digest(path):
    return sha256(path.read_bytes()).hexdigest()


def canonical(value):
    return json.dumps(value, sort_keys=True, separators=(",", ":"), ensure_ascii=False)


def save(path, value):
    path.write_text(canonical(value) + "\n", encoding="utf8")
    path.chmod(0o444)


def install(root, lab, profile, override, extra):
    relative, top = PROFILES[profile]
    origins = {}

    def stage(path, target, *, readonly=True):
        dest = root / target
        dest.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(path, dest)
        origins[dest.relative_to(root).as_posix()] = path.resolve()
        if readonly:
            dest.chmod(0o444)

    deps = (["dma/dma.syl"] if profile == "D" else
            ["extensions/fx.syl", "packages/mul/killable_mul_lo.syl"])
    if profile == "V11":
        deps.append("packages/storage/rf.syl")
    manifest = ['schema_version=1', '[paths]', 'workspace_roots=["src"]', '[dependencies]']
    for source in extra:
        parts = source.split("/")
        if (len(parts) < 2 or not source.endswith(".syl") or
                not all(part.isidentifier() for part in source[:-4].split("/"))):
            raise SystemExit(f"expected package/module.syl under --lab, got {source}")
        if source in deps:
            raise SystemExit(f"duplicate dependency {source}")
        deps.append(source)
    for source in sorted(deps):
        stage(lab / source, Path("vendor") / source)
    for package in sorted({source.split("/")[0] for source in deps}):
        manifest.append(f'{package}={{path="vendor/{package}", version="1.0.0"}}')
        pin = root / "vendor" / package / "syl.toml"
        pin.write_text(f'schema_version=1\n[project]\nname="{package}"\nversion="1.0.0"\n')
        pin.chmod(0o444)
    (root / "syl.toml").write_text("\n".join(manifest) + "\n")
    primary = {"V11": "v0", "P": "extra"}.get(profile, profile.lower())
    binding = Path("bindings") / (primary + ".syl")
    stage(override or HERE / binding, Path("src") / binding, readonly=False)
    source = Path("src") / relative
    inputs = []
    if profile == "P":
        stage(HERE / relative, source)
        stage(HERE / "bindings/p0.syl", Path("src/bindings/p0.syl"))
        inputs.append("cores/ooo/p.syl")
    elif profile != "D":
        inputs.append(relative)
    if profile in ("V0", "V11"):
        inputs.append("cores/inorder/prefix.syl")
    if profile == "V11":
        stage(HERE / "bindings/v11.syl", Path("src/bindings/v11.syl"))
        inputs.extend(["cores/inorder/v0.syl", "cores/inorder/hazard.syl",
                       "cores/inorder/reserved.syl"])
    if profile in ("P0", "P"):
        inputs.append("cores/ooo/base.syl")
    if profile in ("V11", "P"):
        inputs.append("cores/lsu/lsu.syl")
    for name in inputs:
        stage(lab / name, Path("src") / name)
    return str(source), top, origins


def portable(value, root):
    if isinstance(value, list):
        return [portable(x, root) for x in value]
    if isinstance(value, dict):
        return {k: portable(v, root) for k, v in value.items()}
    if isinstance(value, str):
        for prefix in (root.as_uri(), str(root)):
            if value.startswith(prefix + "/"):
                return value[len(prefix) + 1:]
    return value


def products(root):
    return {p.name: digest(p) for p in sorted((root / "rtl").iterdir()) if p.is_file()}


def map_digest(root):
    mapping = portable(json.loads((root / "source-map.json").read_text()), root)
    return sha256(canonical(mapping).encode()).hexdigest()


def sources(root):
    return {p.relative_to(root).as_posix(): digest(p)
            for base in ["src", "vendor"]
            for p in sorted((root / base).rglob("*")) if p.is_file()}


def build(args):
    root = args.out.resolve()
    root.mkdir(parents=True)
    source, top, origins = install(root, args.lab, args.profile, args.binding, args.dependency)
    sylc = Path(shutil.which(os.environ.get("SYLC", "sylc")) or "sylc").resolve()

    compiler_hash = digest(sylc)

    def run(*argv):
        process = subprocess.run([sylc, *argv], cwd=root, capture_output=True, text=True)
        for line in process.stderr.splitlines():
            # Preserve both primary and related locations on the editable originals.
            location = line.lstrip()
            if location.startswith("--> "):
                name, sep, position = location[4:].partition(":")
                if sep and name in origins:
                    line = f"  --> {origins[name]}:{position}"
            print(line, file=sys.stderr)
        if process.returncode:
            raise SystemExit(process.returncode)
        return process.stdout

    expected = None
    if args.verify:
        previous = args.verify.resolve().parent
        expected = json.loads(args.verify.read_text())
        if (not isinstance(expected, dict) or
                expected.get("instance") != json.loads((previous / "instance.json").read_text()) or
                expected.get("compiler_sha256") != compiler_hash or
                expected.get("source_map_sha256") != map_digest(previous) or
                expected.get("rtl_sha256") != products(previous) or
                expected.get("sources") != sources(previous) or
                digest(previous / "syl.toml") != digest(root / "syl.toml")):
            raise SystemExit("stale installed inputs, tool, mapping or generated RTL")
        # Replay never refreshes a lock. Only fixed sibling artifacts are inputs.
        shutil.copyfile(args.verify.parent / "syl.lock", root / "syl.lock")
    else:
        run("deps", "update", "--offline")
    packages = json.loads(run("deps", "check", "--offline", "--json"))
    (root / "syl.lock").chmod(0o444)
    params = [part for value in args.param for part in ("--param", value)]
    run("instance", source, "--top", top, *params, "--out", "instance.json")
    instance = json.loads((root / "instance.json").read_text())
    selected = [source, "--instance", "instance.json"]
    if expected is not None and instance != expected.get("instance"):
        raise SystemExit("stale assembly instance or configuration")
    run("check", *selected)
    report = json.loads(run("inspect", *selected, "--json"))
    hierarchy = portable(report["hierarchy"], root)
    if not any(item.get("assembly") for item in hierarchy):
        raise SystemExit("compiler returned no frozen assembly")
    run("build", *selected, "--source-map", "source-map.json", "--out-dir", "rtl")
    if compiler_hash != digest(sylc):
        raise SystemExit("compiler changed during build")
    record = {
        "schema_version": 1,
        "kind": "syl.nativeAssembly",
        "compiler_sha256": compiler_hash,
        "sources": sources(root),
        "installer_sha256": digest(Path(__file__)),
        "profile": args.profile,
        "instance": instance,
        "dependencies": packages,
        "hierarchy": hierarchy,
        "rtl_sha256": products(root),
        "source_map_sha256": map_digest(root),
    }
    if args.verify and record != expected:
        raise SystemExit("stale assembly record, tool, mapping or generated RTL")
    for path in [root / "instance.json", root / "source-map.json", *(root / "rtl").iterdir()]:
        if path.is_file():
            path.chmod(0o444)
    save(root / "assembly.json", record)
    print(root / "assembly.json")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--profile", choices=PROFILES, required=True)
    parser.add_argument("--lab", type=Path, default=HERE.parents[1])
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--param", action="append", default=[])
    parser.add_argument("--binding", type=Path, help="edited Syl source for this installation")
    parser.add_argument("--dependency", action="append", default=[], metavar="PACKAGE/MODULE.syl",
                        help="include an additional Syl source under --lab, repeat for each file")
    parser.add_argument("--verify", type=Path, help="prior assembly.json with sibling syl.lock")
    try:
        build(parser.parse_args())
    except (OSError, ValueError) as error:
        raise SystemExit(str(error)) from None
