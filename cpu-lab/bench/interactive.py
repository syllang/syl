"""Exercise Syl CPU products in fresh processes and warmed sessions on Linux."""

import argparse
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
sys.path[:0] = [str(HERE), str(ROOT / "scripts")]
import compare_performance as perf
import meter

PRODUCTS = {
    "V0": ("inorder", "v0", "V0Units", [
        ["RF=0", "DUAL=false", "LATENCY=1"],
        ["RF=1", "DUAL=true", "LATENCY=3"],
    ]),
    "P0": ("ooo", "p0", "P0Execute", [
        ["RF=0", "LATENCY=3"],
        ["RF=1", "LATENCY=3"],
    ]),
    "V11": ("inorder", "v11", "V11Units", [
        ["RF=0", "DUAL=false", "LATENCY=1"],
        ["RF=1", "DUAL=true", "LATE=true", "LATENCY=3"],
    ]),
    "P": ("ooo", "p0", "P0Execute", [
        ["RF=0", "GEN_BITS=1", "LATENCY=3"],
        ["RF=1", "GEN_BITS=30", "LATENCY=3"],
    ]),
}
LIMIT_MS = {"navigation": 100, "body": 500, "signature": 500, "lsp_body": 500, "lsp_signature": 500}
TEST = "cutover_tests::product_tests::product_session"


def case_for(workspace, top):
    core, _, _, options = PRODUCTS[top]
    return {
        "root": str(workspace / "product"), "std_root": str(workspace / "examples/std"),
        "top": top, "target": f"cores/{core}/{top.lower()}.syl", "options": options,
        "contribution": "extensions/fx.syl",
        "body": ["lhs[7:0] + rhs[7:0]", "lhs[7:0] - rhs[7:0]"],
        "signature": ["cell FreezeDiv<T: nat>", "cell FreezeDiv<T: nat = 32>"],
        "fault": ["result := quotient", "result := quotient\n    result := quotient"],
    }


def parse_session(text, name):
    line, = re.findall(r"SYL_PERF_PRODUCT (\{.*\})", text)
    payload = json.loads(line)
    if payload["profile"] != "release" or payload["scenario"] != name:
        raise ValueError("wrong profile or session scenario")
    record = payload["record"]
    if any(record["memory"][key] <= 0 for key in ("rss_kib", "hwm_kib")):
        raise ValueError("missing session RSS")
    if name == "live" and len(set(record["digests"])) != 4:
        raise ValueError("expected four distinct designs")
    if name in ("body", "signature", "fault"):
        counters = record["queries"]
        if counters["parsed_file"] != 1 or not (
            counters["workspace_elaboration"] + counters["unit_elaboration"]
        ):
            raise ValueError("edit did not check a new design")
    if name == "fault" and record["result"]["code"] != "E_MIDDLE_DUPLICATE_HARDWARE_DRIVER":
        raise ValueError("missed injected driver conflict")
    return record


def stage_navigation(case, paths, out):
    """The actual closure selected by the Rust resolver, without unrelated roots."""
    source = Path(case["root"])
    for name in paths:
        if not (source / name).resolve().is_relative_to(source) or Path(name).is_absolute():
            raise ValueError(f"unexpected dependency {name}")
        dest = out / name
        dest.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(source / name, dest)
    _, binding, symbol, _ = PRODUCTS[case["top"]]
    target = case["target"]
    declaration = f"bindings/{binding}.syl"
    lines = (out / target).read_text().splitlines()
    declarations = (out / declaration).read_text().splitlines()
    line, = [i for i, row in enumerate(lines) if f"place {symbol}<" in row]
    cell, = [i for i, row in enumerate(declarations) if row.startswith(f"cell {symbol}<")]
    # Native assembly annotations belong to the cell signature. Accept only
    # consecutive complete annotation lines directly attached to that cell.
    dest = cell
    while dest and re.fullmatch(r"@[a-zA-Z_]\w*\(.*\)", declarations[dest - 1]):
        dest -= 1
    column = len(lines[line].split(symbol)[0].encode("utf-16-le")) // 2
    return {
        "source": target, "position": {"line": line, "character": column + 1},
        "definition": {"path": declaration, "line": dest},
        "binding": {"cell_line": cell, "symbol": symbol},
    }


def validate_navigation(root, spec, events, expected):
    """Check the warmup and recorded replies against the immutable version-one source."""
    source = (root / spec["source"]).resolve()
    target = (root / spec["definition"]["path"]).resolve()
    binding = spec["binding"]
    line = binding["cell_line"]
    symbol = binding["symbol"]
    if not target.read_text().splitlines()[line].startswith(f"cell {symbol}<"):
        raise ValueError("wrong binding declaration")
    doc = {"uri": source.as_uri(), "version": 1}
    pending = set()
    opened = ready = False
    replies = 0
    for event in events:
        message = event["message"]
        method = message.get("method")
        params = message.get("params", {})
        if event["direction"] == "client":
            if method == "textDocument/didOpen":
                item = params["textDocument"]
                if opened or item["text"] != source.read_text() or any(item[k] != v for k, v in doc.items()):
                    raise ValueError("unexpected navigation source version")
                opened = True
            elif method == "textDocument/didChange":
                raise ValueError("navigation source changed")
            elif method == "textDocument/definition":
                if not ready or params != {"textDocument": doc, "position": spec["position"]}:
                    raise ValueError("wrong navigation request or stale version")
                pending.add(message["id"])
        elif method == "textDocument/publishDiagnostics" and params.get("uri") == doc["uri"]:
            if not opened or params.get("version") != 1 or params["diagnostics"]:
                raise ValueError("invalid navigation diagnostics or stale version")
            ready = True
        elif method is None and message.get("id") in pending:
            pending.remove(message["id"])
            result = message["result"]
            location, = result if isinstance(result, list) else [result]
            span = location.get("range", location.get("targetRange"))
            end = span["end"]
            if (location.get("uri", location.get("targetUri")) != target.as_uri()
                    or span["start"] != {"line": spec["definition"]["line"], "character": 0}
                    or (end["line"], end["character"]) < (line, len("cell " + symbol))):
                raise ValueError("definition does not cover the requested binding")
            replies += 1
    if pending or replies != expected:
        raise ValueError("missing navigation replies")


def check_rtl(folder, top, selected):
    report = json.loads((folder / "report.json").read_bytes())
    names = (folder / "filelist.f").read_text().splitlines()
    if (report["top"] != top or report["mode"] != "concrete"
            or report["parameters"] != selected["parameters"] or names != report["filelist"]
            or top not in report["modules"] or len(names) != len(report["modules"])):
        raise ValueError("RTL does not match the selected instance")
    interface = report["interface"]
    widths = {port["name"]: port["effective_width"] for port in interface["ports"]}
    if (".".join(interface["canonical_path"]) != selected["top"]
            or len(widths) != len(interface["ports"]) or widths != selected["port_widths"]):
        raise ValueError("concrete ports differ from the session result")
    for name in names:
        if Path(name).name != name or not name.endswith(".sv") or not (folder / name).stat().st_size:
            raise ValueError("bad RTL file list")
    return meter.files(folder, names)


def summary(rows, name, count):
    good = [row for row in rows if row["ok"]]
    values = [ns for row in good for ns in row["record"]["samples_ns"]]
    result = {"successful": len(values), "failed": count - len(values), "ok": len(values) == count}
    if values:
        result.update(p50_ns=perf.rank(values, 50), p95_ns=perf.rank(values, 95),
                      peak_rss_kib=max(row["peak_rss_kib"] for row in good))
        if name in LIMIT_MS:
            result["ok"] &= result["p95_ns"] <= LIMIT_MS[name] * 1_000_000
    return result


def run(args, case, destination, env):
    case_path = destination / "case.json"
    meter.write_json(case_path, case)
    stats = {}
    selected = {}
    rtl = {}
    root = Path(case["root"])
    for name, count in [
        ("switch", 1), ("navigation", 1), ("body", 21), ("signature", 21),
        ("lsp_body", 21), ("lsp_signature", 21), ("fault", 1), ("live", 7), ("cold_0", 7), ("cold_1", 7),
    ]:
        count = 1 if args.calibrate else count
        expected = 21 if name in ("switch", "navigation") else 1
        rows = []
        for index in range(count):
            folder = destination / f"{name}-{index + 1:02}"
            folder.mkdir()
            row = {"ok": False}
            try:
                local_env = dict(env, SYL_CPU_CASE=str(case_path), SYL_CPU_SCENARIO=name)
                if name.startswith("cold_"):
                    choice = int(name[-1])
                    argv = [args.sylc, "build", "--std-root", case["std_root"], "--package-root",
                            root, case["target"], "--top", case["top"], "--out-dir", folder / "rtl"]
                    for option in case["options"][choice]:
                        argv += ["--param", option]
                elif name.startswith("lsp_"):
                    argv = [sys.executable, "-IB", HERE / "feedback.py", "--edit", name[4:],
                            "--lsp", args.lsp, "--root", destination / "navigation-01/src",
                            "--output", folder, "--timeout", str(args.timeout)]
                elif name == "navigation":
                    spec = stage_navigation(case, selected["files"], folder / "src")
                    meter.write_json(folder / "nav.json", spec)
                    argv = [sys.executable, "-B", HERE / "lsp_probe.py", folder / "nav.json",
                            "--root", folder / "src", "--lsp", args.lsp, "--output", folder / "lsp",
                            "--timeout", str(args.timeout)]
                else:
                    argv = [args.session, "--ignored", "--exact", TEST, "--nocapture", "--test-threads=1"]
                row = meter.measure(list(map(str, argv)), root, folder / "run", args.timeout, local_env)
                if name == "navigation" and row.get("returncode") in (0, 1):
                    # lsp_probe exits 1 on a budget miss. Preserve its latency samples.
                    events = (folder / "lsp/lsp.jsonl").read_text().splitlines()
                    validate_navigation(folder / "src", spec, map(json.loads, events), expected + 1)
                    raw = json.loads((folder / "lsp/samples_ms.json").read_bytes())
                    record = {"samples_ns": [round(x * 1e6) for x in raw["navigation"]]}
                    row["ok"] = row["returncode"] == 0 or perf.rank(record["samples_ns"], 95) > 100_000_000
                elif not row["ok"]:
                    raise ValueError("process failed")
                elif name.startswith("lsp_"):
                    record = json.loads((folder / "run/stdout").read_bytes())
                    if record["server_hwm_kib"] <= 0:
                        raise ValueError("missing LSP VmHWM")
                elif name.startswith("cold_"):
                    files = check_rtl(folder / "rtl", case["top"], selected["instances"][choice])
                    if rtl.setdefault(name, files) != files:
                        raise ValueError("unstable emitted RTL")
                    lint = meter.measure([args.verilator, "--lint-only", "-Wno-fatal", "--top-module",
                                          case["top"], "-f", "filelist.f"], folder / "rtl",
                                         folder / "lint", args.timeout, env)
                    row["lint"] = lint
                    if not lint["ok"]:
                        raise ValueError("Verilator rejected emitted RTL")
                    record = {"samples_ns": [row["elapsed_ns"]], "rtl": files}
                else:
                    record = parse_session((folder / "run/stdout").read_text(), name)
                    if name == "switch":
                        selected = record
                row["record"] = record
                values = record["samples_ns"]
                if (len(values) != expected or any(type(x) is not int or x <= 0 for x in values)
                        or row["peak_rss_kib"] <= 0):
                    raise ValueError("invalid latency or peak memory")
            except (OSError, KeyError, IndexError, TypeError, ValueError) as error:
                row.update(ok=False, error=str(error))
            meter.write_json(folder / "result.json", row)
            rows.append(row)
        stats[name] = summary(rows, name, count * expected)
        meter.write_json(destination / "summary.json", stats)
        print(case["top"], name, stats[name], flush=True)
    return stats


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--lab", type=Path, default=HERE.parent)
    parser.add_argument("--binding", type=Path, required=True, help="directory containing bindings/")
    parser.add_argument("--session", required=True, help="release syl_session library test executable")
    parser.add_argument("--sylc", default="sylc")
    parser.add_argument("--lsp", default="syl_lsp")
    parser.add_argument("--verilator", default="verilator")
    parser.add_argument("--top", choices=PRODUCTS, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--timeout", type=int, default=180)
    parser.add_argument("--calibrate", action="store_true", help="one trial per scenario, no signoff")
    parser.add_argument("--reference", type=Path, help="prior output for a matched regression check")
    args = parser.parse_args()
    out = args.output.resolve()
    if out.is_relative_to(args.binding.resolve()):
        raise ValueError("choose an output outside the source tree")
    out.mkdir(parents=True)
    extra = [(args.lab / name, Path("product") / name) for name in ("cores", "packages", "extensions")]
    extra.append((args.binding, Path("product")))
    inputs = perf.copy_inputs(ROOT, out / "inputs", extra=extra)
    case = case_for(out / "inputs", args.top)
    tools = {}
    for name in ("sylc", "session", "lsp", "verilator"):
        path = Path(shutil.which(getattr(args, name)) or getattr(args, name)).resolve(strict=True)
        setattr(args, name, str(path))
        tools[name] = {"path": str(path), "sha256": meter.digest(path)}
        if name != "session":
            tools[name]["version"] = subprocess.check_output([path, "--version"], text=True).strip()
    lock = {
        "top": args.top, "calibration": args.calibrate, "inputs": inputs,
        "revision": perf.git("rev-parse", "HEAD").decode().strip(),
        "registration": meter.digest(HERE / "registration.md"), "seed": 2026,
        "host": meter.host(), "tools": tools,
        "harness": {p.name: meter.digest(p) for p in (
            Path(__file__), HERE / "feedback.py", HERE / "lsp_probe.py", HERE / "meter.py", Path(perf.__file__),
            ROOT / "crates/syl_session/src/cutover_tests/product_tests.rs",
        )},
    }
    meter.write_json(out / "lock.json", lock)
    env = dict(os.environ, SYL_STD_ROOT=case["std_root"], SYL_QUERY_TRACE="0")
    ref = None
    if args.reference:
        old = json.loads((args.reference / "lock.json").read_bytes())
        for key in ("cpu", "platform", "affinity", "python"):
            if lock["host"][key] != old["host"][key]:
                raise ValueError(f"unmatched host {key}")
        for key in ("top", "inputs", "registration", "seed", "harness", "calibration"):
            if lock[key] != old[key]:
                raise ValueError(f"unmatched {key}")
        ref = json.loads((args.reference / "summary.json").read_bytes())
        if any(v["failed"] for v in ref.values()):
            raise ValueError("prior batch has failed trials")
    stats = run(args, case, out, env)
    ok = all(s["ok"] for s in stats.values())
    for name, sha in inputs.items():
        if meter.digest(out / "inputs" / name) != sha:
            raise ValueError(f"measurement mutated {name}")
    if ref:
        regressions = [
            [name, key] for name in stats for key in ("p50_ns", "peak_rss_kib")
            if name != "fault" and key in stats[name] and 100 * stats[name][key] > 115 * ref[name][key]
        ]
        if regressions:
            second = out / "rerun"
            second.mkdir()
            meter.write_json(second / "review_required.json", regressions)
            run(args, case, second, env)
            ok = False
    return 0 if ok else 1


if __name__ == "__main__":
    raise SystemExit(main())
