"""Check a portable Stream regression against two independent Icarus runs."""

from __future__ import annotations

import json
import shutil
import subprocess
from pathlib import Path

INPUTS = {"rst": 1, "up_valid": 1, "up_payload": 8, "down_ready": 1}
OUTPUTS = ("up_ready", "down_valid", "down_payload")
SCOPE = "Tb.CheckedSkid"


def require(ok: bool, message: str) -> None:
    if not ok:
        raise ValueError(message)


def drives(path: Path) -> list[dict]:
    rows = json.loads(path.read_bytes())
    result = []
    for row in rows:
        require(row["clocks"] == ["clk"] and set(row) == {"drive", "clocks"},
                "expected a single clock and input-only stimulus")
        pins = row["drive"]
        require(set(pins) == set(INPUTS), "unexpected RTL stimulus ports")
        for name, width in INPUTS.items():
            bits = pins[name]
            require(len(bits) == width and set(bits) <= {"0", "1"}, f"invalid {name} drive")
        result.append(pins)
    return result


def simulate(work: Path, name: str, rows: list[dict], timeout: int) -> list[dict]:
    def execute(command, log):
        with log.open("wb") as output:
            proc = subprocess.run(command, cwd=work, stdout=output, stderr=subprocess.STDOUT,
                                  timeout=timeout)
        require(proc.returncode == 0, f"{name} RTL run failed, see {log}")

    # Exclude the assertion monitor's error reporting. Only external port
    # observations from the independent simulator determine the RTL verdict.
    bench = Path(__file__).resolve().with_suffix(".sv")
    execute(["iverilog", "-g2012", "-DSYNTHESIS", "-s", "Tb", "-o", f"{name}.vvp",
             bench, f"{name}.sv"], work / f"{name}.build.log")
    log = work / f"{name}.log"
    execute(["vvp", f"{name}.vvp", f"+wave={name}.vcd"], log)
    lines = [line for line in log.read_text().splitlines() if line.startswith("PINS ")]
    require(len(lines) == len(rows) * 2, f"missing or extra samples in {log}")
    samples = []
    for i, line in enumerate(lines):
        cycle, phase = divmod(i, 2)
        _, edge, tick, clock, reset, valid, ready, payload, offered, accept, data = line.split()
        require((int(edge), int(tick), clock) == (cycle + 1, 3 * cycle + 1, str(phase)),
                f"unexpected RTL sample in {log}: {line}")
        require([reset, valid, payload, accept] == [rows[cycle][key] for key in INPUTS],
                f"RTL inputs differ from the replay at edge {edge}")
        samples.append(dict(zip(OUTPUTS, [ready, offered, data])))
    return samples


def score(rows: list[dict], fixed: list[dict], fault: list[dict]) -> dict:
    """Check handshake inputs before each edge and visible state after it."""
    queue = []
    history = []
    first = None
    for i, drive in enumerate(rows):
        cycle = i + 1
        sample = {"cycle": cycle, "drive": drive, "accepted": False, "transferred": False}
        for phase, index in [("before", 2 * i), ("after", 2 * i + 1)]:
            left, right = fixed[index], fault[index]
            sample[phase] = {"fixed": left, "fault": right}
            if index == 0:
                # Uninitialized outputs may still be X before synchronous reset.
                require(drive["rst"] == "1", "missing initial reset")
                continue
            want = {
                "up_ready": str(int(len(queue) < 2)),
                "down_valid": str(int(bool(queue))),
                "down_payload": queue[0] if queue else "00000000",
            }
            where = f"{phase} edge {cycle}"
            require(left == want, f"fixed RTL {where} expected {want}, got {left}")
            # The injected head write is the only allowed difference. It
            # exposes the second accepted byte while both slots are occupied.
            mutant = {**want, "down_payload": queue[-1]} if queue else want
            require(right == mutant, f"fault RTL {where} expected {mutant}, got {right}")
            if left != right and first is None:
                first = {
                    "cycle": cycle, "phase": phase, "rising_tick": str(3 * i + 1),
                    "path": SCOPE + ".down_payload",
                    "fixed": left["down_payload"], "fault": right["down_payload"],
                }
            if phase == "before":
                require(drive["rst"] == "0", "unexpected later reset")
                push = drive["up_valid"] == left["up_ready"] == "1"
                pop = drive["down_ready"] == left["down_valid"] == "1"
                sample.update(accepted=push, transferred=pop)
                if pop:
                    queue.pop(0)
                if push:
                    queue.append(drive["up_payload"])
        history.append(sample)
    require(first and (first["cycle"], first["phase"]) == (3, "after"),
            f"expected the first observable overwrite after edge 3, got {first}")
    require([s["cycle"] for s in history if s["accepted"]] == [2, 3],
            "expected both input transfers under backpressure")
    return {"first_difference": first, "history": history}


def compare_rtl(out: Path, mode: str, timeout: int, emit) -> dict:
    if mode == "off":
        return {"status": "skipped", "reason": "disabled by --no-rtl"}
    missing = [tool for tool in ["iverilog", "vvp"] if not shutil.which(tool)]
    if missing:
        reason = f"missing RTL tools: {', '.join(missing)}"
        require(mode != "required", reason)
        return {"status": "skipped", "reason": reason}

    work = out / "rtl"
    work.mkdir()
    rows = drives(out / "regression.json")
    with (work / "stimulus.txt").open("w", encoding="ascii") as file:
        for row in rows:
            print(*(row[key] for key in INPUTS), file=file)
    samples = {}
    for name in ["fixed", "fault"]:
        emit(name, work / f"{name}.sv")
        samples[name] = simulate(work, name, rows, timeout)
    comparison = score(rows, samples["fixed"], samples["fault"])
    report = {
        "status": "compared", "simulator": "iverilog", "clock": SCOPE + ".clk",
        "cycles": len(rows), "first_difference": comparison["first_difference"],
    }
    (work / "result.json").write_text(
        json.dumps({"schema_version": 1, **report, "history": comparison["history"]}, indent=2)
        + "\n", encoding="utf-8"
    )
    return report
