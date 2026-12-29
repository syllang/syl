#!/usr/bin/env python3
"""Run the installed, offline Syl handoff exercise in a new directory."""

import argparse
import json
import os
import platform
import shutil
import subprocess
import sys
from hashlib import sha256
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
TUTORIAL = "examples/onboarding"
SKID = f"{TUTORIAL}/skid.syl"
PLAN = "examples/verification/skid_test.json"
CHECKED = "examples/formal/checked_skid.syl"
PROBE = "examples/verification/backpressure_test"
SOC = "examples/rv32/soc.syl"
EXE = ".exe" if os.name == "nt" else ""
SIGNAL = "SkidBuffer.down.payload"


def require(condition, detail):
    if not condition:
        raise ValueError(detail)


def digest(path):
    return sha256(path.read_bytes()).hexdigest()


def document(path):
    data = json.loads(path.read_bytes())
    require(data["schema_version"] == 1, f"Unsupported schema in {path.name}")
    return data


def write(path, value):
    path.write_bytes((json.dumps(value, indent=2) + "\n").encode())


def verify_installation(root):
    manifest = document(root / "manifest.json")
    files = manifest["files_sha256"]
    for name, expected in files.items():
        relative = Path(name)
        require(not relative.anchor and ".." not in relative.parts, f"Invalid path {name}")
        path = root / relative
        require(path.resolve().is_relative_to(root) and not path.is_symlink(), f"Invalid path {name}")
        require(digest(path) == expected, f"Package checksum mismatch for {name}")
    for name in ("INSTALL.txt", f"{TUTORIAL}/run.py", SKID, PLAN, CHECKED, SOC,
                 f"{PROBE}.syl", f"{PROBE}.json", f"{TUTORIAL}/firmware.json",
                 f"bin/sylc{EXE}", f"bin/syl_lsp{EXE}"):
        require(name in files, f"Missing package entry {name}")
    require(files[SKID] == manifest["embedded_std_sha256"]["skid.syl"], "SkidBuffer source mismatch")
    guide = (root / "INSTALL.txt").read_text(encoding="utf-8")
    require(guide.startswith(f"Syl {manifest['version']} offline installation\n"), "Guide version mismatch")
    require(f"{TUTORIAL}/run.py --out-dir first-run" in guide, "Missing onboarding instructions")
    firmware = document(root / TUTORIAL / "firmware.json")
    require(files[f"{TUTORIAL}/firmware.hex"] == firmware["image_sha256"], "Wrong RV32 ROM")
    for name, expected in firmware["sources_sha256"].items():
        require(files[name] == expected, f"Firmware source mismatch for {name}")
    return manifest, firmware


class Exercise:
    def __init__(self, root, out, manifest):
        self.out = out
        self.bin = root / "bin"
        self.env = dict(os.environ, PATH=str(self.bin))
        self.env.pop("SYL_STD_ROOT", None)
        self.report = {
            "schema_version": 1,
            "status": "FAIL",
            "version": manifest["version"],
            "target": manifest["target"],
            "tools": {"python": platform.python_version(), "rustc": manifest["rustc"]},
            "manifest_sha256": digest(root / "manifest.json"),
            "files_sha256": manifest["files_sha256"],
            "commands": [],
            "scope": {
                "simulation": "native",
                "rtl": "generated and mapped, no external simulator",
                "board": "unverified",
                "performance": "not measured, run separate cold and incremental benchmarks",
                "rv32": "RV32IM halts on traps, no interrupts or privileged execution",
            },
        }
        (out / "logs").mkdir()

    def verify_versions(self):
        for tool in ("sylc", "syl_lsp"):
            result = subprocess.run(
                [self.bin / (tool + EXE), "--version"], cwd=self.out, env=self.env,
                check=True, capture_output=True, timeout=15,
            )
            version = result.stdout.decode().strip()
            require(version == f"{tool} {self.report['version']}", f"Wrong version of {tool}")
            self.report["tools"][tool] = version

    def run(self, label, *args, error=None):
        argv = ["sylc", "--diagnostics-format", "json", *args]
        entry = {"step": label, "argv": argv, "expected_exit": int(error is not None)}
        self.report["commands"].append(entry)
        proc = subprocess.run(
            [self.bin / ("sylc" + EXE), *argv[1:]], cwd=self.out, env=self.env,
            check=False, capture_output=True, timeout=180,
        )
        entry["exit"] = proc.returncode
        entry["stdout"] = f"logs/{label}." + ("json" if "--json" in args else "txt")
        entry["stderr"] = f"logs/{label}.diagnostics.json"
        (self.out / entry["stdout"]).write_bytes(proc.stdout)
        (self.out / entry["stderr"]).write_bytes(proc.stderr)
        require(proc.returncode == entry["expected_exit"], f"{label} failed. See {entry['stderr']}")
        issues = document(self.out / entry["stderr"])["diagnostics"]
        codes = [issue["code"] for issue in issues]
        require(codes == ([error] if error else []), f"{label} reported {codes}")
        value = (document(self.out / entry["stdout"]) if "--json" in args
                 else proc.stdout.decode().splitlines())
        if error:
            entry["expected_code"] = error
            return value, issues[0]
        return value


def verify_span(path, span, token):
    raw = path.read_bytes()
    require(sha256(raw).hexdigest() == span["sha256"], f"Stale mapping for {path.name}")
    require(token in raw[span["byte_start"]:span["byte_end"]], f"Wrong span for {token!r}")


def skid(run, out, std):
    plan = run("skid", "test", SKID, "--plan", PLAN, "--replay", "steps.json", "--json")
    require(plan["status"] == "PASS" and plan["params"] == {"T_WIDTH": 8}, "Wrong skid parameters")
    require((plan["seed"], plan["cycles"], plan["checks"]) == (42, 7, 10), "Wrong skid sequence")
    require(plan["scoreboards"]["received"] == {"expected": 2, "observed": 2, "matched": 2},
            "Wrong transfer order")
    hits = {key: data["hits"] for key, data in plan["coverage"].items()}
    require(hits == {"stall": 2, "transfer": 2}, "Missing stalls or transfers")
    selected = [SKID, "--top", "SkidBuffer", "--param", "T_WIDTH=8"]
    run("simulate", "sim", *selected, "--stimulus", "steps.json", "--vcd", "skid.vcd")
    run("template", "emit", SKID, "--top", "SkidBuffer", "--out", "skid.sv",
        "--source-map", "skid.map.json")
    sources = document(out / "skid.map.json")["sources"]
    require(any(src["uri"].startswith("syl-std:///") and src["sha256"] == std["stream.syl"]
                for src in sources), "Expected embedded stream.syl. Check nearby standard libraries")
    wire, = run("inspect", "inspect", *selected, "--signal", SIGNAL, "--json")["signals"]
    driver = wire["drivers"][0]
    require(wire["width"] == 8 and wire["id"] == SIGNAL and driver["signal"] == "SkidBuffer.head",
            "Unexpected output width or driver")
    require(wire["clocks"] == ["SkidBuffer.clk"] and wire["latency"]["reason"] == "feedback",
            "Unexpected clock or latency")
    trace = run("trace", "trace", *selected, "--signal", SIGNAL, "--changes", "--vcd", "skid.vcd",
                "--source-map", "skid.map.json", "--json")
    event, = trace["signals"]
    require(trace["vcd"]["provenance"]["status"] == "verified" and not trace["vcd"]["unmapped"]
            and event["path"] == SIGNAL, "Unverified waveform")
    changes = [(row["time"], row["value"]) for row in event["changes"]]
    require(changes[-2:] == [("4", "00010001"), ("15", "00100010")], "Wrong payload waveform")
    verify_span(out / SKID, event["source"], b"down")
    verify_span(out / "skid.sv", event["rtl"], b"down_payload")

    # The source map belongs to the generic template. Deliver the checked
    # fixed-width wrapper so an IP consumer need not guess a parameter value.
    ip = run("handoff", "build", CHECKED, "--top", "CheckedSkid", "--out-dir", "ip", "--json")
    widths = {p["name"]: p["width_expr"] for p in ip["interface"]["ports"]}
    require(widths["up_payload"] == widths["down_payload"] == "8", "Wrong IP port widths")
    require((out / "ip/filelist.f").read_text().splitlines() == ip["filelist"], "Wrong IP file list")
    wrapper = (out / "ip/CheckedSkid.sv").read_bytes()
    require(b"parameter T_WIDTH = 1" in (out / "skid.sv").read_bytes(), "Unexpected template default")
    require(b".T_WIDTH(8)" in wrapper and b"output [7:0] down_payload" in wrapper,
            "The emitted wrapper must bind the 8-bit datapath")
    print("SkidBuffer passed. Two stalls, two transfers, payloads 17 and 34. See ip/filelist.f")
    return {"seed": plan["seed"], "cycles": plan["cycles"], "coverage": hits,
            "signal": SIGNAL, "driver": driver["signal"], "changes": changes[-2:],
            "source_line": event["source"]["range"]["start"]["line"] + 1,
            "rtl_line": event["rtl"]["range"]["start"]["line"] + 1,
            "template": "skid.sv", "template_default_bits": 1,
            "delivery": "ip/filelist.f", "payload_bits": 8}


def backpressure(run, out):
    source = PROBE + ".syl"
    plan, first = run("fault", "test", source, "--plan", PROBE + ".json", "--seed", "7",
                      "--json", "--minimize", "--replay", "reduced.json",
                      "--failure-vcd", "fault.vcd", error="E_TEST_ASSERT")
    failure = plan["failure"]
    require(plan["status"] == "FAIL" and plan["seed"] == 7 and plan["params"] == {"INJECT": True}
            and failure["cycle"] == 19 and failure["path"] == "BackpressureProbe.assert[0]"
            and plan["replay"]["cycle"] == 4 and plan["replay"]["steps"] == 4,
            "Expected a failing assertion minimized from cycle 19 to cycle 4")
    replay = ["sim", source, "--top", "BackpressureProbe", "--stimulus", "reduced.json"]
    _, again = run("replay", *replay, "--param", "INJECT=true", error="E_SIM")
    location = first["location"]
    require(location == again["location"] and f"cycle 4, {failure['path']}" in again["message"],
            "The replay failed at a different assertion")
    raw = (out / source).read_bytes()
    start, end = location["byte_start"], location["byte_end"]
    require(b"payload changed under backpressure" in raw[start:end], "Wrong assertion location")
    trace = run("fault-trace", "trace", source, "--top", "BackpressureProbe",
                "--param", "INJECT=true", "--signal", "BackpressureProbe.payload",
                "--vcd", "fault.vcd", "--changes", "--json")
    event, = trace["signals"]
    require(trace["vcd"]["provenance"]["status"] == "verified"
            and event["changes"][-1]["value"] == "00000001", "Missing stalled payload change")
    verify_span(out / source, event["source"], b"payload")
    normal = run("control", *replay, "--param", "INJECT=false", "--fail-on-x")
    require("BackpressureProbe cycles=4" in normal, "Control replay did not complete")
    print(f"Intentional fault at {source} line {location['start_line']}. "
          "Cycle 19 reduced to 4. The same inputs pass with INJECT=false")
    return {"seed": plan["seed"], "original_cycle": failure["cycle"],
            "replay_cycle": plan["replay"]["cycle"], "assertion": failure["path"],
            "source": source, "line": location["start_line"], "control": "PASS",
            "waveform": "fault.vcd", "changes": event["changes"]}


def rv32(run, out, firmware):
    steps = [{"drive": {"rst": 1}, "clocks": ["clk"], "expect": {"halted": 0, "exit_valid": 0}}]
    steps += [{"drive": {"rst": 0}, "clocks": ["clk"]}] * 10000
    steps.append({"expect": {"halted": 1, "tx": 1, "gpio": 0x54, "exit_valid": 1, "exit_code": 0}})
    (out / "boot.json").write_bytes(json.dumps(steps, separators=(",", ":")).encode())
    selected = [SOC, "--top", "Rv32Soc"]
    build = run("soc", "build", *selected, "--out-dir", "soc", "--json")
    expected = firmware["image_sha256"]
    require(build["memory_images"] == [{"file": "firmware.hex", "sha256": expected}]
            and digest(out / "soc/firmware.hex") == expected, "Built ROM differs from bundled ROM")
    state = run("boot", "sim", *selected, "--fail-on-x", "--stimulus", "boot.json")
    require("Rv32Soc cycles=10001" in state and "gpio=01010100" in state
            and "halted=1" in state and "exit_code=" + "0" * 32 in state, "Unexpected boot state")
    print("RV32IM boot passed after 10001 clocks. GPIO 0x54, exit 0. No board was accessed")
    return {"cycles": 10001, "gpio": 0x54, "exit_code": 0, "halted": True,
            "image_sha256": expected, "built_with": firmware["toolchain"]}


def exercise(root, out):
    manifest, firmware = verify_installation(root)
    require(not out.is_symlink() and not out.exists(), f"Choose a new directory instead of {out}")
    for base in out.resolve().parents:
        require(not (base / "syl.toml").exists(), f"Choose a directory outside the project at {base}")
    for base in (*out.resolve().parents, root, *root.parents):
        for directory in ("examples/std", "share/syl/std"):
            require(not (base / directory).is_dir(),
                    f"Choose a clean location outside the standard library at {base / directory}")
    out.mkdir()
    job = Exercise(root, out, manifest)
    report = job.report
    try:
        job.verify_versions()
        for name in manifest["files_sha256"]:
            if name in (PLAN, CHECKED, SKID, PROBE + ".json", PROBE + ".syl") or (
                name.startswith("examples/rv32/") and name.endswith(".syl")
            ):
                path = out / name
                path.parent.mkdir(parents=True, exist_ok=True)
                shutil.copyfile(root / name, path)
        shutil.copyfile(root / TUTORIAL / "firmware.hex", out / "firmware.hex")
        report["skid"] = skid(job.run, out, manifest["embedded_std_sha256"])
        report["backpressure"] = backpressure(job.run, out)
        report["rv32"] = rv32(job.run, out, firmware)
        report["status"] = "PASS"
    except (OSError, ValueError, KeyError, IndexError, TypeError, subprocess.SubprocessError) as error:
        report["error"] = str(error)
        raise
    finally:
        write(out / "report.json", report)
    print("Open report.json in the output directory for commands and results")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out-dir", type=Path, required=True, help="new directory for results and inputs")
    args = parser.parse_args()
    try:
        exercise(ROOT, args.out_dir.absolute())
    except (OSError, ValueError, KeyError, IndexError, TypeError, subprocess.SubprocessError) as error:
        sys.exit(f"Cannot complete Syl onboarding. {error}")


if __name__ == "__main__":
    main()
