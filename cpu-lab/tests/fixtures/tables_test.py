#!/usr/bin/env python3
"""Replay two geometries against an independent state model and measure RTL expansion."""

import json
import os
import random
import re
import subprocess
import tempfile
from pathlib import Path

SOURCE = Path(__file__).resolve().with_suffix(".syl")
SEED = 2026


def bitmap(matches):
    return "".join(str(int(value)) for value in reversed(matches))


def stimuli(rob_size, lq_size, iq_size):
    rng = random.Random(SEED)
    rob = [0] * rob_size
    load = {}
    issue = {}
    steps = []
    for cycle in range(512):
        reset = cycle in (0, 256)
        ri, li, qi = cycle % rob_size, cycle % lq_size, cycle % iq_size
        tag = 7 if cycle <= lq_size + 1 else rng.randrange(8)
        wake = cycle == lq_size + 1 or (cycle > lq_size and rng.randrange(3) == 0)
        rv = rng.getrandbits(32)
        l_valid = cycle <= lq_size or bool(rng.randrange(2))
        q_valid = cycle <= lq_size or bool(rng.randrange(2))
        inputs = dict(rst=int(reset), rob_en=1, rob_index=ri, rob_value=rv, rob_query=ri,
                      lq_en=1, lq_index=li, lq_valid=int(l_valid), lq_tag=tag, load_tag=tag,
                      iq_en=1, iq_index=qi, iq_valid=int(q_valid), iq_tag=tag, wake_tag=tag,
                      wake_en=int(wake))

        def observe():
            return dict(rob_result=rob[ri],
                        load_matches=bitmap([load.get(i) == tag for i in range(lq_size)]),
                        wake_matches=bitmap([wake and issue.get(i) == tag for i in range(iq_size)]))

        if cycle:
            steps.append(dict(drive=inputs, expect=observe()))
        if reset:
            rob = [0] * rob_size
            load.clear()
            issue.clear()
        else:
            rob[ri] = rv
            load.pop(li, None)
            if l_valid:
                load[li] = tag
            if wake:
                issue = {i: saved_tag for i, saved_tag in issue.items() if saved_tag != tag}
            issue.pop(qi, None)
            if q_valid:
                issue[qi] = tag
        edge = dict(clocks=["clk"], expect=observe())
        if cycle == 0:
            edge["drive"] = inputs
        steps.append(edge)
    return steps


def measured(command, cwd):
    with tempfile.TemporaryFile(mode="w+t") as log:
        process = subprocess.Popen(command, cwd=cwd, stdout=log, stderr=subprocess.STDOUT)
        _, status, usage = os.wait4(process.pid, 0)
        process.returncode = os.waitstatus_to_exitcode(status)
        log.seek(0)
        text = log.read()
    if process.returncode:
        raise SystemExit(text)
    return text, usage.ru_maxrss


def run(work, sizes):
    compiler = os.environ.get("SYLC", "sylc")
    source = work / SOURCE.name
    text = SOURCE.read_text(encoding="ascii")
    if sizes != (16, 32, 8):
        # Keep dimension and loop substitutions separate from data widths.
        sizes_by_name = dict(zip(("ROB", "LQ", "IQ"), sizes))
        text = re.sub(r"const (ROB|LQ|IQ): nat = \d+",
                      lambda match: f"const {match[1]}: nat = {sizes_by_name[match[1]]}", text)
    source.write_text(text, encoding="ascii")
    stim, rtl = (work / name for name in ("stimuli_test.json", "tables_test.sv"))
    stim.write_text(json.dumps(stimuli(*sizes)), encoding="ascii")
    sim, sim_memory = measured([compiler, "sim", str(source), "--top", "Tables",
                                "--stimulus", str(stim), "--fail-on-x"], work)
    _, emit_memory = measured([compiler, "emit", str(source), "--top", "Tables",
                              "--out", str(rtl)], work)
    text, synth_memory = measured([
        "yosys", "-Q", "-T", "-p",
        f'read_verilog -sv "{rtl}"; hierarchy -check -top Tables; '
        'proc; opt; techmap; opt; check -assert; stat; ltp -noff',
    ], work)
    depth = re.search(r"longest topological path.*?length=(\d+)", text, re.IGNORECASE)
    cells = re.search(r"^\s*(\d+)\s+cells\s*$", text, re.MULTILINE)
    if not depth or not cells:
        raise SystemExit(text)
    print(f"ROB={sizes[0]} LQ={sizes[1]} IQ={sizes[2]} {sim.strip()}", flush=True)
    print(f"RTL bytes={rtl.stat().st_size} cells={cells[1]} logic_depth={depth[1]} "
          f"peak_RSS_KiB sim={sim_memory} emit={emit_memory} synth={synth_memory}", flush=True)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as directory:
        for sizes in ((16, 32, 8), (32, 64, 16)):
            run(Path(directory), sizes)
