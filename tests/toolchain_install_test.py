#!/usr/bin/env python3
"""Check native release artifacts in a clean directory outside the source tree."""

import argparse
import hashlib
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import tomllib
from pathlib import Path
from xml.etree import ElementTree
from zipfile import ZipFile

TESTS = Path(__file__).resolve().parent
ROOT = TESTS.parent
EDITOR = ROOT / "editors/vscode"
EXE = ".exe" if os.name == "nt" else ""


def check(condition, detail):
    if not condition:
        raise AssertionError(detail)


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def exercise_inputs():
    paths = [
        "onboarding/run.py", "onboarding/firmware.hex", "onboarding/firmware.json",
        "verification/skid_test.json",
        "verification/backpressure_test.json", "verification/backpressure_test.syl",
        "rv32/core.syl", "rv32/core_decode.syl", "rv32/core_execute.syl",
        "rv32/core_fetch.syl", "rv32/core_muldiv.syl", "rv32/soc.syl",
        "rv32/soc_bus.syl", "rv32/soc_mmio.syl",
        "rv32/firmware/build.py", "rv32/firmware/demo.c", "rv32/firmware/memory.ld",
        "rv32/firmware/soc.h", "rv32/firmware/start.S", "agent/diagnose.py",
    ]
    return {
        "examples/increment.syl": ROOT / "scripts/toolchain/increment.syl",
        "examples/onboarding/skid.syl": ROOT / "examples/std/skid.syl",
        **{f"examples/{path}": ROOT / "examples" / path for path in paths},
    }


def install(dist, sandbox):
    manifest_file = dist / "manifest.json"
    manifest = json.loads(manifest_file.read_bytes())
    check(manifest["schema_version"] == 1, manifest)
    with (ROOT / "Cargo.toml").open("rb") as workspace:
        version = tomllib.load(workspace)["workspace"]["package"]["version"]
    check(manifest["version"] == version, manifest)
    check(re.fullmatch(r"[a-zA-Z0-9_.-]+", manifest["target"]), manifest["target"])
    prefix = f"syl-{version}-{manifest['target']}"
    bundle = dist / f"{prefix}.zip"
    vsix = dist / f"syl-{version}.vsix"
    instructions = dist / "INSTALL.txt"
    payload = sorted([manifest_file, bundle, vsix, instructions])
    expected = "".join(f"{digest(path)}  {path.name}\n" for path in payload)
    check((dist / "SHA256SUMS").read_bytes() == expected.encode(), "release checksum mismatch")

    files = manifest["files_sha256"]
    check(
        set(files)
        == {
            f"bin/sylc{EXE}",
            f"bin/syl_lsp{EXE}",
            "LICENSE",
            "INSTALL.txt",
            *exercise_inputs(),
            f"editor/{vsix.name}",
        },
        files,
    )
    with ZipFile(bundle) as archive:
        names = [f"{prefix}/{file}" for file in [*files, "manifest.json"]]
        check(sorted(archive.namelist()) == sorted(names), archive.namelist())
        if os.name == "nt":
            archive.extractall(sandbox)
        else:
            # A real Unix extractor must preserve the executable bits.
            subprocess.run(["unzip", "-q", bundle, "-d", sandbox], check=True)

    root = sandbox / prefix
    check((root / "INSTALL.txt").read_bytes() == instructions.read_bytes(), "install guide mismatch")
    check((root / "manifest.json").read_bytes() == manifest_file.read_bytes(), "manifest mismatch")
    for name, sha256 in files.items():
        check(digest(root / name) == sha256, f"bad payload digest for {name}")
    check(digest(root / "editor" / vsix.name) == digest(vsix), "VSIX mismatch")
    for name, source in exercise_inputs().items():
        check(files[name] == digest(source), f"offline example mismatch for {name}")
    std = ROOT / "examples/std"
    sources = {path.relative_to(std).as_posix(): digest(path) for path in std.rglob("*.syl")}
    check(sources and manifest["embedded_std_sha256"] == sources, "standard library inventory mismatch")
    return root, vsix, version


def check_vsix(vsix, sandbox, version):
    with ZipFile(vsix) as extension:
        identity = ElementTree.fromstring(extension.read("extension.vsixmanifest")).find(
            ".//{*}Identity"
        )
        package = json.loads(extension.read("extension/package.json"))
        for field in ["version", "publisher", "name"]:
            key = "Id" if field == "name" else field.title()
            check(identity.get(key) == package[field], f"VSIX {field} mismatch")
        check(package["version"] == version, package)
        check(f"{package['publisher']}.{package['name']}" == "syllang.syl", package)
        check("devDependencies" not in package, package)
        settings = package["contributes"]["configuration"]["properties"]
        check(settings["syl.lsp.path"]["default"] == "syl_lsp", settings)
        commands = {entry["command"] for entry in package["contributes"]["commands"]}
        required = {
            "syl.goToDriver",
            "syl.findConsumers",
            "syl.openHardwareReport",
            "syl.goToMappedSource",
        }
        check(required <= commands, f"missing VSIX commands {sorted(required - commands)}")
        members = set(extension.namelist())
        runtime = [
            EDITOR / "extension.js",
            EDITOR / "language-configuration.json",
            EDITOR / "syntaxes/syl.tmLanguage.json",
            *(EDITOR / "edits").rglob("*.js"),
            *(EDITOR / "hardware").rglob("*.js"),
        ]
        for source in runtime:
            name = source.relative_to(EDITOR).as_posix()
            check("extension/" + name in members, f"missing VSIX module {name}")
            check(extension.read("extension/" + name) == source.read_bytes(), name)
        # Every production dependency must be usable without an npm install.
        lock = json.loads((EDITOR / "package-lock.json").read_bytes())
        for name, spec in lock["packages"].items():
            if not name:
                continue
            prefix = f"extension/{name}/"
            if spec.get("dev"):
                check(not any(file.startswith(prefix) for file in members), name)
            else:
                dep = json.loads(extension.read(prefix + "package.json"))
                check(dep["version"] == spec["version"], name)
        extension.extractall(sandbox / "vsix")


def check_reproduction(out, sandbox, invoke):
    # The recipient gets neither the original plan nor the raw stimulus.
    source = "examples/verification/backpressure_test.syl"
    received = shutil.copytree(out / "reproduction", sandbox / "received case")
    files = {path.relative_to(received).as_posix() for path in received.rglob("*") if path.is_file()}
    check(files == {source, "case.json"}, files)
    args = ["sylc", "replay", source, "--case", "case.json", "--json"]
    status = json.loads(invoke(*args, cwd=received).stdout)
    check(status["status"] == "reproduced" and status["observed"]["location"]["line"] == 26, status)
    # A changed waveform must not publish source links, even if all its
    # transitions and the original provenance comment still look right.
    (received / "edited.vcd").write_bytes((out / "fault.vcd").read_bytes() + b"\n")
    result = invoke(
        "sylc", "trace", source, "--case", "case.json", "--vcd", "edited.vcd",
        "--signal", "BackpressureProbe.payload", "--changes", "--json", "--diagnostics-format", "json",
        cwd=received, status=1,
    )
    check(not result.stdout and json.loads(result.stderr)["diagnostics"][0]["code"] == "E_TRACE_STALE",
          (result.stdout, result.stderr))
    with (received / source).open("ab") as changed:
        changed.write(b"\n")
    result = invoke(*args, "--diagnostics-format", "json", cwd=received, status=1)
    check(json.loads(result.stdout)["status"] == "input_mismatch", result.stdout)
    check(json.loads(result.stderr)["diagnostics"][0]["code"] == "E_REPLAY_MISMATCH", result.stderr)


def check_resource(out, report, invoke):
    rom = out / "system/images/firmware.hex"
    check(report["manifest_sha256"] == digest(out / "system/syl.toml"), "wrong resource manifest")
    expected = digest(rom)
    check(report["image_sha256"] == expected == digest(out / "soc/firmware.hex"), "wrong boot image")
    resource = report["resource"]
    check(resource["source"] == "manifest" and resource["sha256"] == expected, resource)
    check(report["exit_code"] == 0 and report["gpio"] == 0x54, report)

    # An explicit override must still honor the project's digest.
    wrong = rom.with_name("wrong.hex")
    wrong.write_bytes(b"00000000\n")
    result = invoke(
        "sylc", "instance", "--manifest", "system/syl.toml", "--top", "Rv32Soc",
        "--resource", "firmware.hex=system/images/wrong.hex", "--diagnostics-format", "json",
        cwd=out, status=1,
    )
    issue, = json.loads(result.stderr)["diagnostics"]
    check(issue["code"] == "E_RESOURCE" and issue["location"]["file"].endswith("soc_bus.syl"), issue)
    check(all(value in issue["message"] for value in ["wrong.hex", expected, digest(wrong)]), issue)


def check_onboarding(root, sandbox, project, env, version, invoke):
    out = sandbox / "first run"
    result = subprocess.run(
        [sys.executable, "-I", "-B", "-O", root / "examples/onboarding/run.py", "--out-dir", out],
        cwd=project,
        env=env,
        capture_output=True,
        check=False,
        timeout=240,
    )
    if result.returncode:
        # This sandbox is temporary. Preserve the failing command and
        # diagnostic before the test runner removes the exercise directory.
        path = out / "report.json"
        commands = json.loads(path.read_bytes())["commands"] if path.is_file() else []
        last = commands[-1] if commands else {}
        log = out / last.get("stderr", "")
        raise AssertionError((result.stdout, result.stderr, last, log.read_bytes() if log.is_file() else b""))
    report = json.loads((out / "report.json").read_bytes())
    check(report["schema_version"] == 1 and report["status"] == "PASS", report)
    check(report["version"] == version, report["version"])
    check(report["manifest_sha256"] == digest(root / "manifest.json"), "wrong manifest")
    check(report["skid"]["changes"] == [["4", "00010001"], ["15", "00100010"]], report["skid"])
    instance = json.loads((out / "skid.json").read_bytes())
    check(instance["parameters"] == {"T_WIDTH": "8"} and instance["tool_version"] == version, instance)
    check(instance["port_widths"]["down_payload"] == 8, instance)
    ip = json.loads((out / "ip/report.json").read_bytes())
    check(ip["mode"] == "concrete" and (out / "ip/filelist.f").is_file(), "missing concrete IP")
    check(json.loads((out / "template.map.json").read_bytes())["mode"] == "template", "missing template")
    check(report["skid"]["rtl_sha256"] == digest(out / "ip/SkidBuffer.sv"), "wrong delivered RTL")
    case = report["backpressure"]
    check((case["original_cycle"], case["replay_cycle"], case["control"]) == (19, 4, "PASS"), case)
    check(case["case_file_sha256"] == digest(out / "reproduction/case.json"), case)
    check((case["replay"], case["conflict"]) == ("reproduced", "input_mismatch"), case)
    check((case["first_difference_cycle"], case["assertion_phase"]) == (3, "rising_pre_update"), case)
    evidence = json.loads((out / "logs/waveforms.json").read_bytes())
    check(evidence["status"] == "matched_samples" and evidence["limits"]["proof"] == "none", evidence)
    check(evidence["native"]["sha256"] == digest(out / "fault.vcd") == digest(out / "reproduced.vcd"),
          "replayed waveform differs from the recorded failure")
    check_reproduction(out, sandbox, invoke)
    check_resource(out, report["rv32"], invoke)
    check(report["scope"]["board"] == "unverified", report["scope"])
    check(report["performance"]["measured"] is False, report["performance"])
    print(result.stdout.decode("utf-8").strip())


def smoke(root, sandbox, project, env, version):
    def invoke(name, *args, status=0, cwd=project):
        executable = shutil.which(name + EXE, path=env["PATH"])
        check(executable and Path(executable) == root / "bin" / (name + EXE), f"{name} not on PATH")
        result = subprocess.run(
            [executable, *args],
            cwd=cwd,
            env=env,
            check=False,
            capture_output=True,
            text=True,
            encoding="utf-8",
            timeout=30,
        )
        check(result.returncode == status, f"{result.args}\n{result.stdout}\n{result.stderr}")
        return result

    for name in ["sylc", "syl_lsp"]:
        check(invoke(name, "--version").stdout.strip() == f"{name} {version}", name)
        help_text = invoke(name, "--help").stdout
        check(f"Usage: {name}" in help_text and "--version" in help_text, f"{name} --help")
    invoke("sylc", "check", "increment.syl")
    invoke("sylc", "fmt", "--check", "increment.syl")
    disabled = invoke(
        "sylc", "check", "--no-std", "--diagnostics-format", "json", "increment.syl", status=1
    )
    diagnostics = json.loads(disabled.stderr)["diagnostics"]
    check(any(d["code"] == "E_IMPORT_RESOLVE" for d in diagnostics), diagnostics)
    invoke("sylc", "emit", "increment.syl", "--out", "increment.sv", "--source-map", "increment.json")
    check("module Increment" in (project / "increment.sv").read_text(), "missing RTL")
    (project / "steps.json").write_text(
        '[{"drive":{"x":2},"expect":{"y":3}},{"drive":{"x":255},"expect":{"y":0}}]'
    )
    invoke(
        "sylc",
        "sim",
        "increment.syl",
        "--top",
        "Increment",
        "--backend",
        "cpu-ref",
        "--stimulus",
        "steps.json",
    )
    counter = sandbox / "counter"
    invoke("sylc", "new", counter)
    invoke("sylc", "check", cwd=counter)
    result = json.loads(invoke("sylc", "test", "--json", cwd=counter).stdout)
    check(result["passed"] > 0 and result["failed"] == 0, result)

    # The demo must find the packaged compiler and work without the checkout.
    result = subprocess.run(
        [sys.executable, "-I", "-B", "-O", root / "examples/agent/diagnose.py"],
        cwd=project,
        env=env,
        check=False,
        capture_output=True,
        timeout=60,
    )
    check(result.returncode == 0, (result.stdout, result.stderr))
    for step in (
        b"E_MIDDLE_DUPLICATE_HARDWARE_DRIVER on line 4",
        b"TestInvert passed in 5 cycles",
        b"Replayed both input values and verified Invert.y in Syl and RTL",
    ):
        check(step in result.stdout, result.stdout)

    check_onboarding(root, sandbox, project, env, version, invoke)

    # Node is a test driver only. No npm, Cargo or checkout is on the child's PATH.
    node = shutil.which("node")
    check(node, "Node is required to exercise the VSIX protocol library")
    subprocess.run(
        [
            node,
            TESTS / "toolchain_stdio_test.js",
            sandbox / "vsix/extension",
            root / "manifest.json",
            root / "bin" / ("syl_lsp" + EXE),
        ],
        cwd=project,
        env=env,
        check=True,
        timeout=40,
    )


def activate(code, root, sandbox, project, env, version):
    runner = sandbox / "test runner"
    runner.mkdir()
    (runner / "package.json").write_text(
        json.dumps(
            {
                "name": "syl-release-test",
                "publisher": "syllang",
                "version": "0.0.0",
                "engines": {"vscode": "^1.82.0"},
            }
        )
    )
    harness = shutil.copy(TESTS / "toolchain_activation_test.js", runner)
    extensions = sandbox / "extensions"
    options = [
        "--disable-telemetry",
        "--disable-updates",
        f"--user-data-dir={sandbox / 'profile'}",
        f"--extensions-dir={extensions}",
    ]
    env = dict(
        env,
        PATH=env["PATH"] + os.pathsep + os.defpath,
        SYL_TEST_VERSION=version,
        SYL_TEST_EXTENSIONS=str(extensions),
    )
    subprocess.run(
        [
            code.parent / "bin/code",
            *options,
            "--install-extension",
            root / f"editor/syl-{version}.vsix",
        ],
        cwd=sandbox,
        env=env,
        check=True,
        timeout=60,
    )
    with (sandbox / "editor.log").open("w+") as log:
        result = subprocess.run(
            [
                "dbus-run-session",
                "--",
                code,
                *options,
                "--ozone-platform=headless",
                "--disable-gpu",
                "--disable-workspace-trust",
                "--skip-welcome",
                "--skip-release-notes",
                f"--extensionDevelopmentPath={runner}",
                f"--extensionTestsPath={harness}",
                project,
            ],
            cwd=sandbox,
            env=env,
            stdout=log,
            stderr=subprocess.STDOUT,
            check=False,
            timeout=90,
        )
        log.seek(0)
        output = log.read()
        check(result.returncode == 0 and "Installed Syl VSIX activated" in output, output)
        print("VS Code activated the installed VSIX and followed std.logic, signal and RTL links")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("dist", type=Path, nargs="?", default=ROOT / "target/dist")
    parser.add_argument(
        "--code", type=Path, help="also launch a Linux VS Code binary, e.g. /usr/share/code/code"
    )
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="syl install [test] ") as tmp:
        sandbox = Path(tmp).resolve()
        for ancestor in sandbox.parents:
            for name in ["examples/std", "share/syl/std", "syl.toml"]:
                check(
                    not (ancestor / name).exists(),
                    f"choose a clean temporary directory outside {ancestor}",
                )
        root, vsix, version = install(args.dist.resolve(), sandbox)
        check_vsix(vsix, sandbox, version)
        project = sandbox / "clean project"
        project.mkdir()
        shutil.copy(root / "examples/increment.syl", project)
        home, temp = sandbox / "home", sandbox / "tmp"
        home.mkdir()
        temp.mkdir()
        env = {k: v for k, v in os.environ.items() if k.upper() in {"SYSTEMROOT", "WINDIR"}}
        env.update(
            PATH=str(root / "bin"),
            HOME=str(home),
            USERPROFILE=str(home),
            TMPDIR=str(temp),
            TMP=str(temp),
            TEMP=str(temp),
        )
        smoke(root, sandbox, project, env, version)
        if args.code:
            activate(args.code.resolve(), root, sandbox, project, env, version)
        print(f"Passed isolated install of {root.name}")


if __name__ == "__main__":
    main()
