#!/usr/bin/env python3
"""Build a native, relocatable Syl toolchain and its offline VS Code extension.

Run with Python 3.11+, Rust, Node 22+ and npm. With cached Cargo and npm
dependencies, repeat with --offline --output target/offline-dist. Verify
the result with python tests/toolchain_install_test.py target/offline-dist.
"""

import argparse
import hashlib
import json
import os
import shutil
import subprocess
import tempfile
import tomllib
from pathlib import Path
from zipfile import ZIP_DEFLATED, ZipFile, ZipInfo

ROOT = Path(__file__).resolve().parents[1]
TARGET = ROOT / "target"
EDITOR = ROOT / "editors/vscode"
ASSETS = ROOT / "scripts/toolchain"
BINS = ("sylc", "syl_lsp")


def digest(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def pretty(obj: dict) -> bytes:
    return (json.dumps(obj, indent=2, sort_keys=True) + "\n").encode()


def archive(path: Path, files: dict[str, bytes], executables: set[str]) -> None:
    # Use one epoch, ordering and set of Unix modes even on Windows. The VSIX
    # packager otherwise inherits the host's umask and npm's file modes.
    with ZipFile(path, "x") as bundle:
        for name, data in sorted(files.items()):
            entry = ZipInfo(name)  # 1980-01-01, the earliest ZIP timestamp
            entry.create_system = 3
            entry.external_attr = (0o100755 if name in executables else 0o100644) << 16
            bundle.writestr(entry, data, compress_type=ZIP_DEFLATED, compresslevel=9)


def native_tools(host: str, commit: str, version: str, offline: bool) -> dict[str, bytes]:
    sysroot = Path(subprocess.check_output(["rustc", "--print", "sysroot"], cwd=ROOT, text=True).strip())
    cargo_home = os.environ.get("CARGO_HOME", Path.home() / ".cargo")
    mappings = [(ROOT, "."), (cargo_home, "/cargo"), (sysroot, "/rust")]
    # With rust-src installed, rustc substitutes local paths for the standard
    # library's virtual source paths. Keep panic locations identical either way.
    sources = sysroot / "lib/rustlib/src/rust"
    if sources.is_dir():
        mappings.append((sources, f"/rustc/{commit}"))
    flags = "\x1f".join(f"--remap-path-prefix={src}={dst}" for src, dst in mappings)
    command = ["cargo", "build", "--release", "--locked", "--target", host, "--target-dir", TARGET]
    if offline:
        command.append("--offline")
    for name in BINS:
        command.extend(["-p", name])
    subprocess.run(command, cwd=ROOT, env=dict(os.environ, CARGO_ENCODED_RUSTFLAGS=flags), check=True)

    files = {}
    for name in BINS:
        binary = TARGET / host / "release" / (name + (".exe" if os.name == "nt" else ""))
        actual = subprocess.check_output([binary, "--version"], text=True, timeout=15).strip()
        if actual != f"{name} {version}":
            raise ValueError(f"expected {name} {version}, got {actual!r}")
        files[f"bin/{binary.name}"] = binary.read_bytes()
    return files


def build_vsix(staging: Path, output: Path, version: str, offline: bool) -> None:
    npm = shutil.which("npm")
    if not npm:
        raise RuntimeError("npm is required to build the VSIX")
    packager = staging / "packager"
    extension = staging / "extension"
    env = dict(os.environ, TZ="UTC", SOURCE_DATE_EPOCH="315532800")
    if offline:
        env["npm_config_offline"] = "true"
    for source, destination in [(ASSETS, packager), (EDITOR, extension)]:
        destination.mkdir()
        for name in ("package.json", "package-lock.json"):
            shutil.copyfile(source / name, destination / name)
        subprocess.run(
            [npm, "ci", "--ignore-scripts", "--omit=dev", "--omit=optional", "--no-audit", "--no-fund"],
            cwd=destination,
            env=env,
            check=True,
        )

    # Stage runtime sources separately from tests, local node_modules and
    # build tools. Change only the staged version, without invoking npm version.
    for pattern in (
        "extension.js",
        "edits/**/*.js",
        "hardware/**/*.js",
        "language-configuration.json",
        "syntaxes/*.json",
        "README.md",
    ):
        for source in EDITOR.glob(pattern):
            destination = extension / source.relative_to(EDITOR)
            destination.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(source, destination)
    shutil.copyfile(ROOT / "LICENSE", extension / "LICENSE")
    shutil.copyfile(ASSETS / ".vscodeignore", extension / ".vscodeignore")
    package = extension / "package.json"
    manifest = json.loads(package.read_bytes())
    manifest["version"] = version
    manifest.pop("devDependencies", None)
    manifest.pop("scripts", None)
    package.write_bytes(pretty(manifest))
    raw = staging / "editor.vsix"
    subprocess.run(
        ["node", packager / "node_modules/@vscode/vsce/vsce", "package", "--no-yarn", "--out", raw],
        cwd=extension,
        env=env,
        check=True,
    )
    with ZipFile(raw) as vsix:
        archive(output, {name: vsix.read(name) for name in vsix.namelist()}, set())


def onboarding_files(root: Path) -> dict[str, bytes]:
    # Only include the exercise inputs. In particular a partial examples/std
    # directory would shadow the complete library embedded in both programs.
    paths = (
        "onboarding/run.py", "onboarding/firmware.hex", "onboarding/firmware.json",
        "verification/skid_test.json",
        "verification/backpressure_test.json", "verification/backpressure_test.syl",
        "rv32/core.syl", "rv32/core_decode.syl", "rv32/core_execute.syl",
        "rv32/core_fetch.syl", "rv32/core_muldiv.syl", "rv32/soc.syl",
        "rv32/soc_bus.syl", "rv32/soc_mmio.syl",
    )
    files = {f"examples/{path}": (root / "examples" / path).read_bytes() for path in paths}
    files["examples/onboarding/skid.syl"] = (root / "examples/std/skid.syl").read_bytes()
    firmware = json.loads(files["examples/onboarding/firmware.json"])
    sources = {
        f"examples/rv32/firmware/{name}": (root / "examples/rv32/firmware" / name).read_bytes()
        for name in ("build.py", "demo.c", "memory.ld", "soc.h", "start.S")
    }
    if (
        firmware["schema_version"] != 1
        or firmware["image_sha256"] != digest(files["examples/onboarding/firmware.hex"])
        or firmware["sources_sha256"] != {name: digest(data) for name, data in sources.items()}
    ):
        raise ValueError("Rebuild the RV32 demo ROM and update examples/onboarding/firmware.json")
    return files | sources


def installation(version: str, prefix: str) -> bytes:
    if os.name == "nt":
        python = "python"
        checksum = f"Get-FileHash -Algorithm SHA256 .\\{prefix}.zip"
        extract = f"Expand-Archive .\\{prefix}.zip -DestinationPath ."
        path = '$env:Path = "$PWD\\bin;$env:Path"'
    else:
        python = "python3"
        sha256 = "shasum -a 256" if "apple-darwin" in prefix else "sha256sum"
        checksum = f"{sha256} {prefix}.zip"
        extract = f"unzip {prefix}.zip"
        path = 'export PATH="$PWD/bin:$PATH"'
    return f"""Syl {version} offline installation

From the download directory, use PowerShell on Windows or a POSIX shell
elsewhere. Check the first command's SHA-256 against a trusted SHA256SUMS
before continuing. Each command after extraction runs from the same shell.

    {checksum}
    {extract}
    cd {prefix}
    {path}
    sylc --version
    syl_lsp --version
    sylc check examples/increment.syl
    sylc emit examples/increment.syl --out increment.sv
    sylc new counter
    cd counter
    sylc test
    cd ..

For future terminals, add this installation's bin directory to PATH.
Both programs include the standard library and need writable temporary storage.
An explicit std root, SYL_STD_ROOT or a nearby share/syl/std or examples/std
can override the embedded sources.

Optional offline exercise with Python 3.11 or later

    {python} -I -B examples/agent/diagnose.py

This script creates a temporary project, locates a duplicate driver using
the compiler's JSON diagnostics, removes that specific duplicate, and
checks both inverter inputs against the simulator. It links the resulting
waveform to the source and generated RTL. It uses no model or network.

Try a complete design handoff with the same Python installation

    {python} -I -B examples/onboarding/run.py --out-dir first-run

Use a new directory outside any other Syl project. Open first-run/report.json
for the commands, tool versions, resource hashes and expected outcomes.
In first-run, skid.json selects the same 8-bit SkidBuffer for inspection,
simulation and RTL. Use ip/filelist.f for delivery. The separate template.sv
still accepts a width override and defaults to 1 bit.

The intentional backpressure fault at cycle 19 reduces to cycle 4. Copy the
reproduction directory to a clean location to replay it with the same Syl
version. To try this in place, run the following from the installation.

    cd first-run/reproduction
    sylc replay examples/verification/backpressure_test.syl --case case.json --json
    cd ../..

For this case, exit code 0 and status reproduced confirm the expected
fault. The payload changes on rising edge 3. The assertion fires before
the update on edge 4. The control simulation with INJECT=false passes
on the same four steps. Changing the received source or supplying a
conflicting parameter produces input_mismatch. The comparison in
first-run/logs/waveforms.json covers the recorded and replayed samples
through the failure. It does not prove correctness for other inputs.

The RV32IM demo boots from the image pinned in first-run/system/syl.toml.
The included ROM needs no external compiler. To rebuild it with LLVM 22.1.8
(clang, ld.lld and llvm-objcopy), use a separate new directory.

    {python} -I -B examples/rv32/firmware/build.py rom

Compare rom/firmware.hex with examples/onboarding/firmware.hex. The demo
writes the exit status and executes EBREAK. The core halts on traps and
omits interrupts and privileged execution. This exercise
does not run an RTL simulator or access a physical board. Cold-start and
incremental measurements require a separate Linux source checkout. In the
performance command in first-run/report.json, replace BASELINE with a
trusted local Git revision that supports the same benchmarks.

To enable VS Code, install editor/syl-{version}.vsix via Install from VSIX,
then open a .syl file in a trusted workspace. Restart VS Code after changing
PATH or set syl.lsp.path in user settings to the absolute syl_lsp executable
path and reload the window.
""".encode()


def package(staging: Path, output: Path, offline: bool) -> None:
    with (ROOT / "Cargo.toml").open("rb") as workspace:
        version = tomllib.load(workspace)["workspace"]["package"]["version"]
    rustc = subprocess.check_output(["rustc", "-vV"], cwd=ROOT, text=True).splitlines()
    compiler = dict(line.split(": ", 1) for line in rustc[1:] if ": " in line)
    host = compiler["host"]
    prefix = f"syl-{version}-{host}"
    files = native_tools(host, compiler["commit-hash"], version, offline)
    binaries = set(files)
    output.mkdir()
    vsix = output / f"syl-{version}.vsix"
    build_vsix(staging, vsix, version, offline)
    files[f"editor/{vsix.name}"] = vsix.read_bytes()
    files["LICENSE"] = (ROOT / "LICENSE").read_bytes()
    files["INSTALL.txt"] = installation(version, prefix)
    (output / "INSTALL.txt").write_bytes(files["INSTALL.txt"])
    files["examples/increment.syl"] = (ASSETS / "increment.syl").read_bytes()
    files["examples/agent/diagnose.py"] = (ROOT / "examples/agent/diagnose.py").read_bytes()
    files.update(onboarding_files(ROOT))

    std = ROOT / "examples/std"
    manifest = pretty(
        {
            "schema_version": 1,
            "version": version,
            "target": host,
            "rustc": rustc[0],
            "embedded_std_sha256": {
                path.relative_to(std).as_posix(): digest(path.read_bytes())
                for path in std.rglob("*.syl")
            },
            "files_sha256": {name: digest(data) for name, data in files.items()},
        }
    )
    files["manifest.json"] = manifest
    (output / "manifest.json").write_bytes(manifest)
    archive(
        output / f"{prefix}.zip",
        {f"{prefix}/{name}": data for name, data in files.items()},
        {f"{prefix}/{name}" for name in binaries},
    )
    checksums = "".join(
        f"{digest(path.read_bytes())}  {path.name}\n" for path in sorted(output.iterdir())
    )
    (output / "SHA256SUMS").write_bytes(checksums.encode())


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--offline", action="store_true", help="only use cached Cargo and npm dependencies"
    )
    parser.add_argument(
        "--output", type=Path, default=TARGET / "dist", help="new directory (default target/dist)"
    )
    args = parser.parse_args()
    output = args.output.absolute()
    if output.exists() or output.is_symlink():
        parser.error(f"{output} already exists, choose a new --output directory")
    output.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=output.parent) as tmp:
        staging = Path(tmp)
        package(staging, staging / "dist", args.offline)
        (staging / "dist").rename(output)
    print(f"Toolchain, VSIX, manifest and SHA256SUMS written to {output}")


if __name__ == "__main__":
    try:
        main()
    except (OSError, subprocess.SubprocessError, ValueError, RuntimeError) as error:
        raise SystemExit(f"Cannot package Syl. {error}") from None
