"""Produce and verify records using exactly one revision's Python SDK per process."""
import json
from pathlib import Path
import subprocess
import sys

from syltest import Design, ReplayError


def require(ok, detail):
    if not ok:
        raise AssertionError(detail)


def rejected(design, path, reason):
    try:
        design.replay_session(path)
    except ReplayError as exc:
        require(reason in str(exc), exc)
        print(path.name, str(exc)[:90])
    else:
        raise AssertionError(f"accepted {path}")


def multiply(design, trace):
    with design.sim(record=trace) as dut:
        dut.reset(drive=dict(req_valid=0, req_lhs=0, req_rhs=0, req_token=0, kill_valid=0,
                             kill_token=0, rsp_ready=0, stall=0, flush=0))
        dut.poke(req_valid=1, req_lhs=0xffffffff, req_rhs=3, req_token=7)
        dut.expect(req_ready=1, rsp_valid=0)
        dut.step()
        dut.expect(rsp_valid=1, rsp_value=0xfffffffd, rsp_token=7, req_ready=0)
        dut.step(drive={"req_valid": 0})
        dut.expect(rsp_valid=1, rsp_token=7)
        dut.poke(kill_valid=1, kill_token=7)
        dut.expect(rsp_valid=0)
        dut.step()
        dut.poke(kill_valid=0)
        dut.expect(rsp_valid=0, req_ready=1)
        dut.step(drive=dict(req_valid=1, req_token=8, req_lhs=9, req_rhs=5))
        dut.expect(rsp_token=8, rsp_value=45, rsp_valid=1)
        dut.step(drive=dict(req_valid=0, rsp_ready=1))
        dut.expect(rsp_valid=0)
        cycles = dut.cycle
    report = design.replay_session(trace)
    require(report.failure is None and report.cycle == cycles == 6, report)
    rows = [json.loads(line) for line in trace.read_text().splitlines()]
    require(rows[0]["schema_version"] == 1 and rows[-1] == {"end": len(rows) - 2}, rows[0])
    bad = trace.with_suffix(".changed.jsonl")
    rows[1]["reply"]["cycle"] += 1
    bad.write_text("".join(json.dumps(row) + "\n" for row in rows))
    rejected(design, bad, "diverged at request 1")


def fifo_run(design, trace):
    with design.sim(record=trace) as dut:
        write = dut.domain("wclk", period=10, reset="wrst")
        read = dut.domain("rclk", period=14, phase=2, reset="rrst")
        reset = dut.reset_together(write, read, min_edges=2, drive=dict(push=0, pop=0, wdata=0))
        require((reset.time, reset.groups) == (16, 4), reset)
        require(dut.next_event().time == 20, "incorrect write phase")
        group = dut.next_event(drive=dict(push=1, wdata=17), read=("empty", "wbin"))
        require(group.time == 30 and group.clocks == ("rclk", "wclk")
                and group.counts == {"rclk": 3, "wclk": 4}
                and group.pre == {"empty": 1, "wbin": 0}
                and group.post == {"empty": 1, "wbin": 1}, group)
        dut.poke(push=0)
        for tick in (40, 44, 50, 58, 60, 70, 72, 80, 86):
            group = dut.next_event(read=("empty", "rdata"), drive={"pop": int(tick == 86)})
            require(group.time == tick and group.pre["empty"] == int(tick <= 72), group)
            require(group.post["empty"] == int(tick < 72 or tick == 86), group)
            if tick == 72:
                require(group.post["rdata"] == 17, group)
            if tick == 86:
                require(group.pre["rdata"] == 17, group)
    report = design.replay_session(trace)
    require(report.failure is None and report.cycle == 15, report)
    rows = [json.loads(line) for line in trace.read_text().splitlines()]
    row = next(r for r in rows if r.get("reply", {}).get("time") == 30)
    row["reply"]["pre"]["wbin"] = row["reply"]["values"]["wbin"]
    changed = trace.with_suffix(".changed.jsonl")
    changed.write_text("".join(json.dumps(row) + "\n" for row in rows))
    rejected(design, changed, "diverged at request")


def legacy_schedule(design):
    command = [design.sylc, "sim", design.source, "--top", design.top,
               "--param", "T_WIDTH=8", "--param", "DEPTH=4", "--interactive"]
    requests = [{"op": "schedule", "clocks": {"wclk": {"period": 10}}},
                {"op": "step", "clocks": ["wclk"], "drive": {"wrst": "1"}},
                {"op": "close"}]
    proc = subprocess.run(command, text=True, check=True, capture_output=True,
                          input="".join(json.dumps(r) + "\n" for r in requests))
    greeting, invalid, valid, bye = map(json.loads, proc.stdout.splitlines())
    require(greeting["schema_version"] == 1 and invalid["error"]["code"] == "invalid"
            and not invalid["terminal"] and invalid["cycle"] == invalid["step"] == 0
            and valid["ok"] and valid["cycle"] == 1 and bye["ok"], proc.stdout)
    print("legacy schedule rejection", invalid)


if __name__ == "__main__":
    label = sys.argv[1]
    root = Path.cwd()
    product = Design("killable_mul_lo.syl", "KillableMulLo", params={"WIDTH": 32, "LATENCY": 1})
    fifo = Design("fifo.syl", "AsyncFifo", params={"T_WIDTH": 8, "DEPTH": 4})
    grouped = root / "fifo.jsonl"
    if label == "multiclock":
        fifo_run(fifo, grouped)
    else:
        legacy_schedule(fifo)
        rejected(fifo, grouped, "invalid recorded request 1")
    multiply(product, root / f"{label}.jsonl")
    if label != "multiclock":
        require(product.replay_session(root / "multiclock.jsonl").cycle == 6, label)
    print(label, "passed")
