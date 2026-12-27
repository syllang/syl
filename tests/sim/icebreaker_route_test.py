"""Require a timed 12 MHz design with the expected five iCEBreaker v1.0b pins."""

import json
import math
from pathlib import Path


def check_route(report, constraints):
    pins = {"clk": "35", "button_n": "10", "tx": "9", "led_n": "37", "error_n": "11"}
    commands = [line.partition("#")[0].split() for line in constraints.splitlines()]
    expected = [["set_io", name, pin] for name, pin in pins.items()]
    if sorted(filter(None, commands)) != sorted(expected):
        raise ValueError("unexpected iCEBreaker pin assignments")
    if report["utilization"]["SB_IO"]["used"] != len(pins):
        raise ValueError("wrong number of routed I/O pins")
    clocks = report["fmax"]
    if len(clocks) != 1:
        raise ValueError("expected one routed clock")
    clock = next(iter(clocks.values()))
    achieved = clock["achieved"]
    if clock["constraint"] != 12 or not math.isfinite(achieved) or achieved < 12:
        raise ValueError(f"iCEBreaker 12 MHz timing check failed ({clock})")
    print(f"PASS IcebreakerLogger routed estimate {achieved:.2f} MHz, target 12 MHz")


if __name__ == "__main__":
    check_route(json.loads(Path("route.json").read_text()), Path("icebreaker.pcf").read_text())
