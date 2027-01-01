"""Replay the saved external pins against the exact emitted system bundle."""

import argparse
import hashlib
import json
from pathlib import Path
import re
import shutil
import sys

sys.path.insert(0, str(Path(__file__).resolve().parent))
from engine_test import replay


def rerun(source, out, inject=False):
    manifest = json.loads((source / "rtl.json").read_text())
    out.mkdir(parents=True)
    for name, digest in manifest.items():
        path = (source / name).resolve()
        if not path.is_relative_to(source) or hashlib.sha256(path.read_bytes()).hexdigest() != digest:
            raise ValueError(f"stale RTL {name}")
        dest = out / name
        dest.parent.mkdir(exist_ok=True)
        shutil.copyfile(path, dest)
    (out / "filelist.f").write_text("".join(f"{name}\n" for name in manifest))
    inputs, outputs = json.loads((source / "ports.json").read_text())
    rows = [json.loads(line) for line in (source / "pins.jsonl").read_text().splitlines()]
    expected = json.loads((source / "result.json").read_text())
    if not rows or len(rows) != expected["cycles"]:
        raise ValueError("truncated pin history")
    if not inject:
        replay(out, inputs, outputs, rows)
        print("replayed", len(rows), "cycles")
        return
    # Only alter a pin at a true SRAM handshake. The scoreboard must
    # observe the first returned instruction on the correct response edge.
    history = json.loads((source / "transactions.json").read_text())
    fetch = next(row for row in history if row["master"] == "cpu")
    step = fetch["fire"]
    pins, signals, _ = rows[step]
    if not (pins["ram_ready"] and signals["ram_valid"] and not signals["ram_write"]):
        raise AssertionError("fault site is not a physical SRAM read")
    pins["ram_rdata"] ^= 1
    try:
        replay(out, inputs, outputs, rows)
    except AssertionError as error:
        failure = re.match(r"step (\d+) rsp_data:", str(error))
        if not failure or int(failure[1]) != 2 * fetch["response"]:
            raise
        print(f"caught RAM bit flip at cycle {step} on {error}")
        (out / "detected.txt").write_text(str(error) + "\n")
    else:
        raise AssertionError("RAM bit flip escaped the transcript comparison")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source", type=Path)
    parser.add_argument("--out", required=True, type=Path)
    parser.add_argument("--inject", action="store_true")
    args = parser.parse_args()
    rerun(args.source.resolve(), args.out.resolve(), args.inject)
