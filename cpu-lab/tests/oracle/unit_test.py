"""Public black-box check of the shared units against the transaction oracles."""

import argparse
import json
import os
import random
import subprocess
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent))
from oracle import Cfu, Mul


class Simulation:
    def __init__(self, lab, source, name, **params):
        args = [os.environ.get("SYLC", "sylc"), "sim", lab / source,
                "--package-root", lab, "--interactive", "--top", name]
        for key, value in params.items():
            args.extend(["--param", f"{key}={value}"])
        self.process = subprocess.Popen(args, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                        text=True)
        hello = json.loads(self.process.stdout.readline())
        if hello["event"] != "ready" or hello["schema_version"] != 1:
            raise ValueError(hello)
        print(name, params, hello["source_sha256"])
        self.inputs = {p["name"]: 0 for p in hello["ports"]
                       if p["direction"] == "in" and not p["clock"]}
        self.outputs = [p["name"] for p in hello["ports"] if p["direction"] == "out"]
        self.edge(rst=1)

    def send(self, **message):
        print(json.dumps(message), file=self.process.stdin, flush=True)
        response = json.loads(self.process.stdout.readline())
        if not response["ok"]:
            raise RuntimeError(response)
        return response.get("values", {})

    def edge(self, **pins):
        drive = self.inputs | pins
        values = self.send(op="step", drive={k: format(v, "b") for k,v in drive.items()},
                           read=self.outputs)
        self.send(op="step", clocks=["clk"])
        for key, bits in values.items():
            drive[key] = int(bits, 2) if set(bits) <= {"0","1"} else bits
        return drive

    def close(self):
        self.send(op="close")
        self.process.stdin.close()
        self.process.stdout.close()
        if self.process.wait():
            raise RuntimeError("simulator failed")


def exercise_mul(lab, rng, latency):
    sim = Simulation(lab, "packages/mul/killable_mul_lo.syl", "KillableMulLo",
                     WIDTH=32, LATENCY=latency)
    monitor = Mul(latency)
    payload = {}
    count = 0
    try:
        for cycle in range(420):
            draining = cycle >= 400
            if not draining and not payload and rng.randrange(4):
                payload = dict(req_valid=1, req_token=cycle, req_lhs=rng.getrandbits(32),
                               req_rhs=rng.getrandbits(32))
            pins = {} if draining else dict(kill_valid=int(rng.random() < .15),
                                             kill_token=max(0,cycle-rng.randrange(latency+2)),
                                             stall=int(rng.random() < .2), flush=int(cycle == 177))
            row = sim.edge(**payload, **pins, rsp_ready=int(draining or rng.random() < .75))
            monitor.sample(**row)
            if row["req_ready"] or row["flush"]:
                payload = {}
            count += row["rsp_valid"] & row["rsp_ready"]
        monitor.finish()
        if count < 50:
            raise AssertionError(("too few results", count))
        print("  multiply responses", count)
    finally:
        sim.close()


def exercise_cfu(lab, rng):
    sim = Simulation(lab, "extensions/fx.syl", "CountCfu", T=32)
    monitor = Cfu()
    payload = {}
    count = drains = 0
    try:
        for cycle in range(620):
            draining = cycle >= 600
            if not draining and not payload and rng.randrange(3):
                payload = dict(valid=1, tag=cycle, lhs=rng.getrandbits(32), rhs=rng.getrandbits(32))
            row = sim.edge(**payload, permit=int(draining or rng.random()<.7),
                           kill=int(not draining and rng.random()<.1),
                           local_reset=int(not draining and rng.random()<.1),
                           cmd_ready=int(draining or rng.random()<.5),
                           respond=int(draining or rng.random()<.5),
                           out_ready=int(draining or rng.random()<.6))
            del row["busy"]
            monitor.sample(**row)
            if row["ready"] or row["kill"] or row["local_reset"]:
                payload = {}
            count += row["out_valid"] & row["out_ready"]
            drains += row["drained"]
        monitor.finish()
        if not drains or count < 25:
            raise AssertionError(("insufficient CFU coverage", count, drains))
        print("  CFU responses", count, "drains", drains)
    finally:
        sim.close()


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--mul-lab", type=Path, default=HERE.parents[1])
    parser.add_argument("--fx-lab", type=Path, default=HERE.parents[1])
    parser.add_argument("--seed", type=int, default=20261230)
    args = parser.parse_args()
    for latency in (1, 3, 6):
        exercise_mul(args.mul_lab, random.Random(args.seed), latency)
    exercise_cfu(args.fx_lab, random.Random(args.seed))
