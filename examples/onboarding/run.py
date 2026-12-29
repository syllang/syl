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
PROBE = "examples/verification/backpressure_test"
SOC = "examples/rv32/soc.syl"
EXE = ".exe" if os.name == "nt" else ""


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
    for name in ("INSTALL.txt", f"{TUTORIAL}/run.py", SKID, PLAN, SOC,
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
            "embedded_std_sha256": manifest["embedded_std_sha256"],
            "commands": [],
            "performance": {
                "measured": False,
                "requires": "Linux, trusted local Git revisions, pinned Rust, Python with tarfile.data_filter"
                            " and cached Cargo dependencies",
                "command": "python3 -B scripts/compare_performance.py BASELINE HEAD --offline > timings.json",
                "metrics": {"process": "cli.check_mvp", "cold": "session.cold_mvp_hwir",
                            "incremental": "scale_100.leaf_body_edit_hwir"},
                "summary": "summary.matched",
            },
            "scope": {
                "simulation": "native",
                "rtl": "generated and mapped, no external simulator",
                "formal": "not run",
                "board": "unverified",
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

    def run(self, label, *args, cwd=".", error=None):
        argv = ["sylc", "--diagnostics-format", "json", *args]
        entry = {"step": label, "cwd": cwd, "argv": argv, "expected_exit": int(error is not None)}
        if error:
            entry["expected_code"] = error
        self.report["commands"].append(entry)
        proc = subprocess.run(
            [self.bin / ("sylc" + EXE), *argv[1:]], cwd=self.out / cwd, env=self.env,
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
            return value, issues[0]
        return value

    def verify_instance(self, instance, source, module, parameters, project=None):
        require(instance["schema_version"] == 1 and instance["tool_version"] == self.report["version"]
                and instance["mode"] == "concrete" and instance["module"] == module
                and instance["parameters"] == parameters, f"Wrong instance for {module}")
        expected = dict(self.report["files_sha256"])
        expected.update({f"std/{name}": sha for name, sha in self.report["embedded_std_sha256"].items()})
        if project:
            expected["syl.toml"] = digest(project / "syl.toml")
        inputs = {item["path"]: item["sha256"] for item in instance["inputs"]}
        require(source in inputs and inputs.items() <= expected.items(), f"Wrong source for {module}")

    def verify_delivery(self, directory, build, instance):
        path = self.out / directory
        require(document(path / "report.json") == build, f"Stale report in {directory}")
        files = (path / "filelist.f").read_text().splitlines()
        require(files == build["filelist"] and files and all((path / name).is_file() for name in files),
                f"Wrong file list in {directory}")
        ports = {p["name"]: p["effective_width"] for p in build["interface"]["ports"]}
        require(build["mode"] == "concrete" and build["top"] == instance["module"]
                and build["parameters"] == instance["parameters"] and ports == instance["port_widths"],
                f"Delivered interface differs from {instance['module']}")


def verify_span(path, span, token):
    raw = path.read_bytes()
    require(sha256(raw).hexdigest() == span["sha256"], f"Stale mapping for {path.name}")
    require(token in raw[span["byte_start"]:span["byte_end"]], f"Wrong span for {token!r}")


def skid(job):
    run, out = job.run, job.out
    plan = run("skid", "test", SKID, "--plan", PLAN, "--replay", "steps.json", "--json")
    require(plan["status"] == "PASS" and plan["params"] == {"T_WIDTH": 8}, "Wrong skid parameters")
    require((plan["seed"], plan["cycles"], plan["checks"]) == (42, 7, 10), "Wrong skid sequence")
    require(plan["scoreboards"]["received"] == {"expected": 2, "observed": 2, "matched": 2},
            "Wrong transfer order")
    hits = {key: data["hits"] for key, data in plan["coverage"].items()}
    require(hits == {"stall": 2, "transfer": 2}, "Missing stalls or transfers")
    run("instance", "instance", SKID, "--top", "SkidBuffer", "--param", "T_WIDTH=8",
        "--out", "skid.json")
    instance = document(out / "skid.json")
    job.verify_instance(instance, SKID, "SkidBuffer", {"T_WIDTH": "8"})
    widths = instance["port_widths"]
    require(widths["up_payload"] == widths["down_payload"] == 8, "Wrong instance port widths")
    selected = [SKID, "--instance", "skid.json"]
    run("check", "check", *selected)
    run("simulate", "sim", *selected, "--stimulus", "steps.json", "--vcd", "skid.vcd")
    run("template", "emit", SKID, "--top", "SkidBuffer", "--out", "template.sv",
        "--source-map", "template.map.json")
    template = document(out / "template.map.json")
    require(template["mode"] == "template" and template["parameters"] == {}
            and b"parameter T_WIDTH = 1" in (out / "template.sv").read_bytes(),
            "Expected a generic template with a 1-bit default")
    run("emit", "emit", *selected, "--out", "skid.sv",
        "--source-map", "skid.map.json")
    mapping = document(out / "skid.map.json")
    require(mapping["mode"] == "concrete" and mapping["parameters"] == instance["parameters"],
            "Source map does not match the concrete instance")
    stream = job.report["embedded_std_sha256"]["stream.syl"]
    require(any(src["uri"].startswith("syl-std:///") and src["sha256"] == stream
                for src in mapping["sources"]), "Expected embedded stream.syl. Check nearby standard libraries")
    top = instance["top"]
    signal = f"{top}.down.payload"
    wire, = run("inspect", "inspect", *selected, "--signal", signal, "--json")["signals"]
    driver = wire["drivers"][0]
    require(wire["width"] == 8 and wire["id"] == signal and driver["signal"] == f"{top}.head",
            "Unexpected output width or driver")
    require(wire["clocks"] == [f"{top}.clk"] and wire["latency"]["reason"] == "feedback",
            "Unexpected clock or latency")
    trace = run("trace", "trace", *selected, "--signal", signal, "--changes", "--vcd", "skid.vcd",
                "--source-map", "skid.map.json", "--json")
    event, = trace["signals"]
    require(trace["vcd"]["provenance"]["status"] == "verified" and not trace["vcd"]["unmapped"]
            and event["path"] == signal, "Unverified waveform")
    changes = [(row["time"], row["value"]) for row in event["changes"]]
    require(changes[-2:] == [("4", "00010001"), ("15", "00100010")], "Wrong payload waveform")
    verify_span(out / SKID, event["source"], b"down")
    verify_span(out / "skid.sv", event["rtl"], b"down_payload")

    ip = run("handoff", "build", *selected, "--out-dir", "ip", "--json")
    job.verify_delivery("ip", ip, instance)
    rtl = digest(out / "skid.sv")
    require(digest(out / "ip/SkidBuffer.sv") == rtl, "Mapped RTL differs from the delivered module")
    print("SkidBuffer passed. Two stalls, two transfers, payloads 17 and 34. See ip/filelist.f")
    return {"seed": plan["seed"], "cycles": plan["cycles"], "coverage": hits,
            "instance": "skid.json", "signal": signal, "driver": driver["signal"], "changes": changes[-2:],
            "source": SKID, "source_map": "skid.map.json", "waveform": "skid.vcd",
            "source_line": event["source"]["range"]["start"]["line"] + 1,
            "rtl_line": event["rtl"]["range"]["start"]["line"] + 1,
            "template": "template.sv", "template_map": "template.map.json", "template_default_bits": 1,
            "rtl": "skid.sv", "rtl_sha256": rtl,
            "delivery": "ip/filelist.f", "payload_bits": 8}


def fault_waveforms(job, source, case):
    run, out = job.run, job.out
    payload, clock = "BackpressureProbe.payload", "BackpressureProbe.clk"
    selected = ["trace", source, "--case", "reproduction/case.json", "--vcd", "fault.vcd",
                "--signal", payload, "--json"]
    trace = run("fault-trace", *selected, "--signal", clock, "--changes")
    signals = {s["path"]: s for s in trace["signals"]}
    verify_span(out / source, signals[payload]["source"], b"payload")
    evidence = run("waveforms", *selected, "--compare", "reproduced.vcd", "--clock", clock)
    assertion = evidence["assertion"]
    require(evidence["status"] == "matched_samples" and evidence["replay"]["canonical_sha256"] == case["sha256"]
            and evidence["native"]["sha256"] == evidence["peer"]["sha256"] == digest(out / "fault.vcd")
            and assertion["original_cycle"] == 19 and assertion["cycle"] == 4
            and assertion["path"] == case["expected"]["path"] and assertion["phase"] == "rising_pre_update",
            "The case and the two recordings disagree")
    verify_span(out / source, assertion["source"], b"payload changed under backpressure")

    # The control has a different parameter digest. Verify each history
    # against its own configuration before locating the first changed value.
    control = run("control-trace", "trace", source, "--top", "BackpressureProbe", "--param", "INJECT=false",
                  "--vcd", "control.vcd", "--signal", payload, "--changes", "--json")
    changes = signals[payload]["changes"]
    rises = [row["time"] for row in signals[clock]["changes"] if row["value"] == "1"]
    require(trace["vcd"]["provenance"]["status"] == control["vcd"]["provenance"]["status"] == "verified"
            and changes[:-1] == control["signals"][0]["changes"] and changes[-2]["value"] == "00000000"
            and changes[-1]["value"] == "00000001" and changes[-1]["time"] == rises[2],
            "Expected the stalled payload to change on the third rising edge")
    return {"waveform": "fault.vcd", "control_waveform": "control.vcd", "changes": changes,
            "evidence": "logs/waveforms.json", "first_difference_cycle": 3,
            "assertion_phase": assertion["phase"]}


def backpressure(job):
    run, out = job.run, job.out
    source = PROBE + ".syl"
    copy = out / "reproduction" / source
    copy.parent.mkdir(parents=True)
    shutil.copyfile(out / source, copy)
    plan, first = run("fault", "test", source, "--plan", PROBE + ".json", "--seed", "7",
                      "--json", "--minimize", "--replay", "reduced.json",
                      "--case-out", "reproduction/case.json",
                      "--failure-vcd", "fault.vcd", error="E_TEST_ASSERT")
    failure = plan["failure"]
    require(plan["status"] == "FAIL" and plan["seed"] == 7 and plan["params"] == {"INJECT": True}
            and failure["cycle"] == 19 and failure["path"] == "BackpressureProbe.assert[0]"
            and plan["replay"]["cycle"] == 4 and plan["replay"]["steps"] == 4,
            "Expected a failing assertion minimized from cycle 19 to cycle 4")
    location = first["location"]
    case = document(out / "reproduction/case.json")
    job.verify_instance(case["instance"], source, "BackpressureProbe", {"INJECT": True})
    expected = case["expected"]
    require(case["kind"] == "assertion" and case["seed"] == plan["seed"]
            and case["plan_sha256"] == digest(out / (PROBE + ".json"))
            and case["stimulus"] == json.loads((out / "reduced.json").read_bytes())
            and case["replay_cycle"] == 4 and expected["cycle"] == 19
            and expected["code"] == first["code"] and expected["path"] == failure["path"]
            and expected["location"]["line"] == location["start_line"], "Wrong exported failure")
    raw = (out / source).read_bytes()
    start, end = location["byte_start"], location["byte_end"]
    require(b"payload changed under backpressure" in raw[start:end], "Wrong assertion location")

    # A second engineer gets only the source and the case, without the
    # original plan, reduced stimulus or command-line parameter bindings.
    replay = ["replay", source, "--case", "case.json", "--json"]
    result = run("replay", *replay, "--vcd", "../reproduced.vcd", cwd="reproduction")
    observed = result["observed"]
    require(result["status"] == "reproduced" and result["original_cycle"] == 19
            and result["replay_cycle"] == observed["cycle"] == 4
            and result["instance_sha256"] == case["instance_sha256"]
            and observed["path"] == failure["path"] and observed["phase"] == expected["phase"] == "rising"
            and observed["location"]["byte_start"] == start and observed["location"]["byte_end"] == end,
            "Replay failed to reproduce the same assertion")
    conflict, _ = run("conflict", *replay, "--param", "INJECT=false", cwd="reproduction",
                      error="E_REPLAY_MISMATCH")
    require(conflict["status"] == "input_mismatch" and conflict["observed"] is None,
            "A parameter override must not reproduce the case")
    normal = run("control", "sim", source, "--top", "BackpressureProbe", "--stimulus", "reduced.json",
                 "--param", "INJECT=false", "--fail-on-x", "--vcd", "control.vcd")
    require("BackpressureProbe cycles=4" in normal, "Control replay did not complete")
    observations = fault_waveforms(job, source, case)
    print(f"Intentional fault at {source} line {location['start_line']}. "
          "Cycle 19 reproduced at 4. The same inputs pass with INJECT=false")
    print("The payload changes on rising edge 3. The assertion fires before the update on edge 4")
    print("Share the reproduction directory to try the same case")
    return {"seed": plan["seed"], "original_cycle": failure["cycle"],
            "replay_cycle": plan["replay"]["cycle"], "assertion": failure["path"],
            "case": "reproduction/case.json", "case_file_sha256": digest(out / "reproduction/case.json"),
            "replay": result["status"], "conflict": conflict["status"], "phase": observed["phase"],
            "source": source, "line": location["start_line"], "control": "PASS",
            **observations}


def rv32(job, firmware):
    run, out = job.run, job.out
    project = out / "system"
    expected = firmware["image_sha256"]
    manifest = ('schema_version = 1\n[paths]\nworkspace_roots = ["."]\n'
                '[resources."firmware.hex"]\npath = "images/firmware.hex"\n'
                f'sha256 = "{expected}"\n')
    (project / "syl.toml").write_bytes(manifest.encode())
    run("soc-instance", "instance", "--manifest", "syl.toml", "--top", "Rv32Soc",
        "--out", "soc.json", cwd="system")
    instance = document(project / "soc.json")
    job.verify_instance(instance, SOC, "Rv32Soc", {"CLKS_PER_BIT": "16"}, project)
    resource, = instance["resources"]
    require(resource["declared"] == "firmware.hex" and resource["source"] == "manifest"
            and resource["path"] == "images/firmware.hex" and resource["sha256"] == expected,
            "The manifest did not select the bundled ROM")
    # Build outside the project and boot inside it. Neither working
    # directory has an image named firmware.hex beside the command.
    build = run("soc", "build", "--manifest", "system/syl.toml", "--instance", "system/soc.json",
                "--out-dir", "soc", "--json")
    job.verify_delivery("soc", build, instance)
    require(build["memory_images"] == [{"file": "firmware.hex", "sha256": expected}]
            and digest(out / "soc/firmware.hex") == expected, "Built ROM differs from bundled ROM")
    steps = [{"drive": {"rst": 1}, "clocks": ["clk"], "expect": {"halted": 0, "exit_valid": 0}}]
    steps += [{"drive": {"rst": 0}, "clocks": ["clk"]}] * 10000
    steps.append({"expect": {"halted": 1, "tx": 1, "gpio": 0x54, "exit_valid": 1, "exit_code": 0}})
    (project / "boot.json").write_bytes(json.dumps(steps, separators=(",", ":")).encode())
    state = run("boot", "sim", "--manifest", "syl.toml", "--instance", "soc.json",
                "--fail-on-x", "--stimulus", "boot.json", cwd="system")
    require(f"{instance['top']} cycles=10001" in state and "gpio=01010100" in state
            and "halted=1" in state and "exit_code=" + "0" * 32 in state, "Unexpected boot state")
    print("RV32IM boot passed after 10001 clocks. GPIO 0x54, exit 0. No board was accessed")
    return {"cycles": 10001, "gpio": 0x54, "exit_code": 0, "halted": True,
            "instance": "system/soc.json", "resource": resource, "manifest": "system/syl.toml",
            "manifest_sha256": digest(project / "syl.toml"), "delivery": "soc/filelist.f",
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
            if name in (PLAN, SKID, PROBE + ".json", PROBE + ".syl"):
                path = out / name
            elif name.startswith("examples/rv32/") and name.endswith(".syl"):
                path = out / "system" / name
            else:
                continue
            path.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(root / name, path)
        images = out / "system/images"
        images.mkdir()
        shutil.copyfile(root / TUTORIAL / "firmware.hex", images / "firmware.hex")
        report["skid"] = skid(job)
        report["backpressure"] = backpressure(job)
        report["rv32"] = rv32(job, firmware)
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
