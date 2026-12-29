#!/usr/bin/env python3
"""Diagnose and verify one safe repair in a disposable, offline Syl project."""

import argparse
import hashlib
import json
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path
from urllib.parse import unquote

CODE = "E_MIDDLE_DUPLICATE_HARDWARE_DRIVER"
FILE = Path("src/invert.syl")
CONDITIONS = {
    "unchanged_document_version",
    "unchanged_source_and_workspace",
    "single_error",
    "adjacent_identical_output_drives",
    "writable_unlinked_workspace_file",
    "clean_recheck",
    "passing_plan_observing_output",
}
PLAN = json.dumps(
    {
        "schema_version": 1,
        "top": "Invert",
        "steps": [{"drive": {"x": x}, "expect": {"y": 1 - x}} for x in (0, 1)],
    }
).encode("utf-8")
SOURCE = """// Inverter — diagnostic spans count UTF-8 bytes.
cell Invert(x: in Bit, y: out Bit) {
    y := not x
    y := not x
}

cell TestInvert(clk: in Clock, rst: in Reset) {
    reg x: Bit reset(rst, 0)
    next x := not x
    signal y: Bit
    place Invert(x: x, y: y)
    assert(y xor x)
}
""".encode("utf-8")


class Unresolved(Exception):
    """Keep the original report for a human or another tool."""

    def __init__(self, report):
        self.report = report
        super().__init__("Unresolved Syl diagnostics")


def require(condition, message):
    if not condition:
        raise RuntimeError(message)


def remove_duplicate(path, diagnostic, query):
    # This rule applies only to this fixture, with two identical adjacent drives.
    require(not path.is_symlink() and path.stat().st_nlink == 1, "Linked source")
    source = path.read_bytes()
    require(source == SOURCE, "Source changed since the check")
    location = diagnostic["location"]
    require(location and Path(location["file"]) == FILE, "Unexpected diagnostic target")
    require(unquote(location["uri"]) == unquote(path.resolve().as_uri()), "Wrong URI")
    start, end = location["byte_start"], location["byte_end"]
    require(0 <= start < end < len(source), "Invalid source range")
    require(location["start_line"] == source.count(b"\n", 0, start) + 1, "Wrong line")
    require(source[start:end] == b"y := not x", "Unexpected drive")
    line_start = source.rfind(b"\n", 0, start) + 1
    line = source[line_start : end + 1]
    require(
        line_start >= len(line) and line == source[line_start - len(line) : line_start],
        "Drives differ",
    )

    # The compiler must also identify the preceding line as a conflicting drive.
    related = (note["location"] for note in diagnostic["related"])
    require(
        any(
            other
            and other["uri"] == location["uri"]
            and other["byte_start"] == start - len(line)
            and other["byte_end"] == end - len(line)
            for other in related
        ),
        "Missing matching driver location",
    )
    # Match the compiler's proposal against this local rule before verifying
    # it. Never interpret a suggestion or an arbitrary path as an instruction.
    proposal = query("fix")
    edit = proposal["candidate"]
    require(proposal["status"] == "candidate" and proposal["verification"] is None, proposal)
    require(edit["schema_version"] == 1 and edit["document_version"] == 0, edit)
    require(edit["kind"] == "remove_duplicate_output_drive" and edit["code"] == CODE, edit)
    require(set(edit["requires"]) == CONDITIONS, "Unknown applicability conditions")
    require(edit["uri"] == location["uri"] and edit["output"] == "y", edit)
    require(edit["remove"]["byte_start"] == line_start, edit)
    require(edit["remove"]["byte_end"] == end + 1, edit)
    require(edit["expected_text"].encode("utf-8") == line and edit["new_text"] == "", edit)
    edited = source[:line_start] + source[end + 1 :]
    require(edit["source_sha256"] == hashlib.sha256(source).hexdigest(), edit)
    require(edit["edited_sha256"] == hashlib.sha256(edited).hexdigest(), edit)
    proof = query(
        "fix", "--verify", "-", "--plan", "plan.json",
        stdin=json.dumps(proposal).encode("utf-8"),
    )
    require(proof["status"] == "verified" and proof["candidate"] == edit, proof)
    result = proof["verification"]
    require(result["status"] == "PASS" and result["replay"] == "pass", result)
    require(result["observations"] == result["checks"] == 2, result)
    require(result["plan_sha256"] == hashlib.sha256(PLAN).hexdigest(), result)
    require((path.parent.parent / "plan.json").read_bytes() == PLAN, "Changed plan")
    require(query("fix") == proposal, "Changed workspace")

    # Only replace the generated file in this private temporary project.
    with tempfile.NamedTemporaryFile(dir=path.parent, delete=False) as staged:
        staged.write(edited)
    pending = Path(staged.name)
    try:
        require(not path.is_symlink() and path.stat().st_nlink == 1, "Linked source")
        require(path.read_bytes() == source, "Changed source")
        pending.replace(path)
    finally:
        pending.unlink(missing_ok=True)


def repair(path, report, explainable, query):
    # Treat explanations as guidance. Only this local rule can edit a source.
    issues = report.get("diagnostics")
    if not isinstance(issues, list) or len(issues) != 1:
        raise Unresolved(report)
    issue = issues[0]
    if (
        not isinstance(issue, dict)
        or issue.get("code") != CODE
        or issue.get("severity") != "error"
        or CODE not in explainable
    ):
        raise Unresolved(report)
    try:
        guide = query("explain", CODE)
        require(guide["code"] == CODE, "Wrong explanation")
        require(isinstance(guide["suggestion"], str) and guide["suggestion"], "No advice")
        remove_duplicate(path, issue, query)
    except (KeyError, TypeError, ValueError, AttributeError, RuntimeError, OSError):
        # Preserve the original report if discovery, explanation or verification fails.
        raise Unresolved(report) from None
    print(f"{CODE} on line {issue['location']['start_line']}")
    print(guide["suggestion"])
    print("Verified both inputs on the compiler overlay before replacing the fixture")


def verify(project, invoke, query):
    suite = query("test", "--cycles", "4", "--reset-cycles", "1")
    require(suite["passed"] == 1 and suite["failed"] == 0, suite)
    (case,) = suite["tests"]
    require(case["name"] == "TestInvert" and case["status"] == "PASS", case)
    require(case["cycles"] == 5, case)
    print(f"{case['name']} passed in {case['cycles']} cycles")

    result = query("test", "--plan", "plan.json", "--replay", "steps.json")
    require(result["status"] == "PASS" and result["checks"] == 2, result)
    require(result["replay"]["kind"] == "pass", result)
    invoke(
        "sim", str(FILE), "--top", "Invert", "--stimulus", "steps.json", "--vcd", "run.vcd"
    )
    invoke("emit", "--top", "Invert", "--out", "design.sv", "--source-map", "map.json")

    selection = ["--top", "Invert", "--signal", "Invert.y"]
    index = query("inspect", *selection)
    trace = query(
        "trace", *selection, "--vcd", "run.vcd", "--source-map", "map.json", "--changes"
    )
    require(trace["vcd"]["provenance"]["status"] == "verified", trace)
    (sample,) = trace["signals"]
    require(sample["path"] == index["selected"] and sample["value"] == "0", sample)
    changes = [(row["time"], row["value"]) for row in sample["changes"]]
    require(changes == [("0", "1"), ("1", "0")], changes)
    original = index["signals"][0]["source"]
    source = sample["source"]
    keys = ("uri", "range", "byte_start", "byte_end")
    require(all(source[k] == original[k] for k in keys), "Source locations differ")
    digest = hashlib.sha256((project / FILE).read_bytes()).hexdigest()
    require(source["sha256"] == digest, "Stale source")
    rtl = (project / "design.sv").read_bytes()
    location = sample["rtl"]
    require(hashlib.sha256(rtl).hexdigest() == location["sha256"], "Stale RTL")
    require(rtl[location["byte_start"] : location["byte_end"]] == b"y", location)
    print("Replayed both input values and verified Invert.y in Syl and RTL")
    print(f"Emitted {len(rtl)} bytes of SystemVerilog")


def diagnose(sylc, project):
    def run(*args, stdin=None):
        return subprocess.run([sylc, *args], cwd=project, capture_output=True, input=stdin)

    discovery = run("capabilities", "--json")
    discovery.check_returncode()
    capabilities = json.loads(discovery.stdout)
    require(capabilities["schema_version"] == 1, "Unsupported capabilities schema")
    commands = {cmd["name"]: cmd for cmd in capabilities["commands"]}
    diagnostics = capabilities["diagnostics"]
    require(diagnostics["stream"] == "stderr", "Unexpected diagnostic stream")
    location = diagnostics["location"]
    require(location["byte_base"] == 0 and location["end_exclusive"], "Unexpected spans")

    def invoke(*args, expected=0, stdin=None):
        result = run("--no-std", *diagnostics["args"], *args, stdin=stdin)
        require(result.returncode == expected, result.stderr.decode("utf-8", "replace"))
        report = json.loads(result.stderr)
        require(
            report["schema_version"] == diagnostics["schema_version"] == 1,
            "Unsupported diagnostics schema",
        )
        if expected == 0:
            require(not report["diagnostics"], report["diagnostics"])
        return result.stdout, report

    def query(name, *args, stdin=None):
        # test --json and test --plan FILE --json have distinct reports.
        flags = set(args) | {"--json"}
        (contract,) = (
            output
            for output in commands[name]["outputs"]
            if output["stream"] == "stdout"
            and output["format"] == "json"
            and flags.issuperset(output.get("when_present", []))
            and flags.isdisjoint(output.get("when_absent", []))
        )
        text, _ = invoke(name, *args, "--json", stdin=stdin)
        data = json.loads(text)
        version = contract["schema_version"]
        if version is None:
            require("schema_version" not in data, name)
        else:
            require(version == data["schema_version"] == 1, name)
        require(all(field in data for field in contract["fields"]), name)
        return data

    (project / "syl.toml").write_text(
        "[paths]\nworkspace_roots = ['src']\n", encoding="utf-8"
    )
    path = project / FILE
    path.parent.mkdir()
    path.write_bytes(SOURCE)
    (project / "plan.json").write_bytes(PLAN)
    _, report = invoke("check", expected=capabilities["exit_codes"]["failure"])
    repair(path, report, diagnostics.get("explainable_codes", []), query)
    invoke("check")
    verify(project, invoke, query)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--sylc", default="sylc", help="Path to a built sylc binary")
    args = parser.parse_args()
    executable = shutil.which(args.sylc)
    if not executable:
        parser.error(f"Cannot find {args.sylc}")
    with tempfile.TemporaryDirectory(prefix="syl-agent-") as directory:
        try:
            diagnose(Path(executable).resolve(), Path(directory))
        except Unresolved as problem:
            print(json.dumps(problem.report), file=sys.stderr)
            sys.exit(1)
