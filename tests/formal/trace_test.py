"""Cross-check the Stream counterexample, source links and aligned RTL samples."""

from __future__ import annotations

import hashlib
import json
from pathlib import Path
from urllib.parse import unquote_to_bytes, urlsplit

from rtl_test import INPUTS, OUTPUTS, SCOPE, require


def matches(record: dict, fields: dict, what: str) -> None:
    for key, value in fields.items():
        require(record[key] == value, f"{what} expected {key}={value}, got {record[key]}")


def linked_bytes(link: dict, file: Path) -> bytes:
    # Read the known input or emitted output, never a path supplied by a map.
    content = file.read_bytes()
    uri = urlsplit(link["uri"])
    expected = urlsplit(file.resolve().as_uri())
    # Python and the compiler may percent-escape different path characters.
    require(uri.scheme == "file" and uri.netloc == expected.netloc and not uri.query
            and not uri.fragment and unquote_to_bytes(uri.path) == unquote_to_bytes(expected.path),
            f"wrong file for link to {file}")
    require(link["sha256"] == hashlib.sha256(content).hexdigest(), f"stale digest for {file}")
    start, end = link["byte_start"], link["byte_end"]
    require(0 <= start < end <= len(content), f"invalid source range in {file}")
    return content[start:end]


def verify_traces(run, out: Path, design: Path, std: Path, mutant: Path,
                  top: str, steps: list[dict], rtl: dict) -> tuple[dict, dict]:
    payload, head = f"{top}.down.payload", f"{top}.buffered.head"
    first, second = (step["drive"]["up_payload"] for step in steps[1:3])
    roots = {"fixed": std, "fault": mutant}
    files = {
        "inspect_payload": "logs/inspect-payload.json",
        "trace_fixed": "logs/trace-fixed.json", "trace_fault": "logs/trace-fault.json",
        "trace_stale": "logs/trace-stale.diagnostics.json",
    }
    inspect = run("inspect-payload", "inspect", "--signal", payload)
    port, = inspect["signals"]
    matches(port, {"id": payload, "width": 8, "physical_name": "down_payload"}, "inspect")
    provenance = {}
    for name, expected in (("fixed", first), ("fault", second)):
        query = run(f"trace-{name}", "trace", "--vcd", out / f"{name}.vcd", "--at", "7",
                    "--signal", payload, "--signal", head, std=roots[name])
        matches(query, {"at": "7", "comparison": None, "mismatch": None}, "native trace")
        provenance[name] = query["vcd"]["provenance"]
        matches(provenance[name], {"status": "verified", "schema_version": 1}, "native source")
        signals = {s["path"]: s for s in query["signals"]}
        require(set(signals) == {payload, head}, "missing native head or output")
        for signal in signals.values():
            matches(signal, {"value": expected, "width": 8}, f"{name} at tick 7")
        matches(signals[payload]["source"], port["source"], "trace vs inspect")
        require(b"down:" in linked_bytes(signals[payload]["source"], design),
                "wrong public output declaration")
        require(b"reg head:" in linked_bytes(signals[head]["source"], roots[name] / "skid.syl"),
                "wrong SkidBuffer head declaration")

    require(provenance["fixed"] != provenance["fault"], "the mutation must change the digest")
    # Even though the interface is identical, the replay's internal state
    # must never be linked to the repaired implementation.
    run("trace-stale", "trace", "--vcd", out / "fault.vcd", "--signal", head,
        error="E_TRACE_STALE")
    summary = {
        "signal": payload, "native": provenance, "stale_source_rejected": True,
        "rtl": {"status": "skipped"},
    }
    if rtl["status"] != "compared":
        return summary, files

    work = out / "rtl"
    files.update(rtl_fixed_map="rtl/fixed.map.json", rtl_fault_map="rtl/fault.map.json",
                 trace_stale_map="logs/trace-stale-map.diagnostics.json")
    run("trace-stale-map", "trace", "--vcd", out / "fixed.vcd", "--signal", payload,
        "--source-map", work / "fault.map.json", error="E_TRACE_MAP")
    pins = {top + "." + pin.replace("_", "."): pin for pin in (*INPUTS, *OUTPUTS)}
    selection = [arg for path in pins for arg in ("--signal", path)]
    clock = f"{top}.clk"

    def compare(name, left, right, expected=None, *, both_rtl=False):
        files[name.replace("-", "_")] = f"logs/{name}.json"
        report = run(name, "trace", "--vcd", (work if both_rtl else out) / f"{left}.vcd",
                     *(["--scope", "Tb"] if both_rtl else []),
                     "--compare", work / f"{right}.vcd", "--compare-scope", "Tb",
                     "--clock", clock, "--source-map", work / f"{left}.map.json", *selection,
                     std=roots[left], error="E_TRACE_MISMATCH" if expected else None)
        comparison = report["comparison"]
        matches(comparison, {"clock": clock, "alignment": "rising_edge", "samples": "4",
                             "equal": expected is None}, name)
        matches(comparison["coverage"], {"complete": True, "left_edges": "4", "right_edges": "4",
                                         "warning": None}, name)
        if both_rtl:
            require(report["vcd"]["provenance"]["status"] == "unverified", name)
        else:
            require(report["vcd"]["provenance"] == provenance[left], name)
        require(comparison["vcd"]["provenance"]["status"] == "unverified", name)
        signals = {s["path"]: s for s in report["signals"]}
        require(set(signals) == set(pins), f"{name} must include all seven nonclock pins")
        matches(signals[payload]["source"], port["source"], name)
        for path, pin in pins.items():
            signal = signals[path]
            physical = f"{SCOPE}.{pin}"
            require(signal["vcd_path"] == (physical if both_rtl else path), name)
            require(signal["compared"]["vcd_path"] == physical, name)
            link = signal["rtl"]
            require(link["path"] == f"{top}.{pin}"
                    and linked_bytes(link, work / f"{left}.sv") == pin.encode(), name)
            if not expected or path != expected["path"]:
                require(signal["value"] == signal["compared"]["value"], f"{name} differs on {pin}")
        if expected:
            matches(report["mismatch"], expected, name)
            signal = signals[expected["path"]]
            require((signal["value"], signal["compared"]["value"])
                    == (expected["left"], expected["right"]), name)
            diagnostics = json.loads((out / f"logs/{name}.diagnostics.json").read_bytes())
            error, = [d for d in diagnostics["diagnostics"] if d["severity"] == "error"]
            matches(error["location"], {key: signal["source"][key]
                                        for key in ("uri", "byte_start", "byte_end")}, name)
            return comparison, {key: report["mismatch"][key] for key in expected}
        require(report["mismatch"] is None, name)
        return comparison, None

    fixed, _ = compare("trace-fixed-rtl", "fixed", "fixed")
    # Native simulation stops before committing the failed edge. When the
    # consumer returns ready on edge four, Icarus completes the dequeue.
    final = None
    if steps[-1]["drive"]["down_ready"] == "1":
        final = {"path": f"{top}.up.ready", "time": "4", "left_tick": "10", "right_tick": "10",
                 "left": "0", "right": "1"}
    _, final = compare("trace-fault-rtl", "fault", "fault", final)
    overwrite = {"path": payload, "time": "3", "left_tick": "7", "right_tick": "7",
                 "left": first, "right": second}
    matches(rtl["first_difference"], {"cycle": 3, "phase": "after", "rising_tick": "7",
                                      "fixed": first, "fault": second}, "pin monitor")
    _, overwrite = compare("trace-overwrite", "fixed", "fault", overwrite)
    compare("trace-rtl-pair", "fixed", "fault", overwrite, both_rtl=True)
    summary["rtl"] = {"status": "compared", "clock": fixed["clock"], "samples": int(fixed["samples"]),
                      "fixed_equal": fixed["equal"], "fault_pre_update_difference": final,
                      "first_difference": overwrite, "stale_map_rejected": True}
    return summary, files
