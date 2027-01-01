"""Check native and emitted RTL traces for the shared Syl multiplier."""

import argparse
from dataclasses import dataclass
import hashlib
import json
from pathlib import Path
import random
import subprocess


LAB = Path(__file__).resolve().parents[2]
SOURCE = Path("packages/mul/killable_mul_lo.syl")
TESTBENCH = Path(__file__).with_suffix(".sv")
FLAG_PORTS = ("rst", "req_valid", "rsp_ready", "kill_valid", "stall", "flush")
WORD_PORTS = ("req_lhs", "req_rhs", "req_token", "kill_token")
MASK = (1 << 32) - 1


@dataclass(frozen=True)
class Transaction:
    due: int
    token: int
    value: int


def input_frames(latency, seed):
    rng = random.Random(seed)
    frames = []

    def emit(**settings):
        frame = dict.fromkeys(FLAG_PORTS + WORD_PORTS, 0)
        frame["rsp_ready"] = 1
        frame.update(settings)
        frames.append(frame)

    emit(rst=1, req_valid=1, req_token=1)
    # No stalls: verify exact latency, consecutive receipts and extreme products.
    operands = [(0, MASK), (MASK, MASK), (0x80000000, 7),
                (0x80000000, 2), (0x12345678, 0xFFFFFF01)]
    for token, (lhs, rhs) in enumerate(operands, 1):
        emit(req_valid=1, req_token=token, req_lhs=lhs, req_rhs=rhs)
    for _ in range(latency + 1):
        emit()

    # Freeze the final output, then let it retire without input advancement.
    emit(req_valid=1, req_token=10, req_lhs=17, req_rhs=23)
    for _ in range(latency - 1):
        emit(rsp_ready=0)
    for _ in range(4):
        emit(req_valid=1, req_token=11, req_lhs=100, req_rhs=200, rsp_ready=0)
    emit(req_valid=1, req_token=11, stall=1)
    emit(req_valid=1, req_token=11, req_lhs=100, req_rhs=200)
    # Kill the new entry while stalled. Retry the same token on a later edge.
    emit(req_valid=1, req_token=11, kill_valid=1, kill_token=11, stall=1)
    emit(req_valid=1, req_token=11, kill_valid=1, kill_token=11)
    emit(req_valid=1, req_token=11, req_lhs=31, req_rhs=37)
    for _ in range(latency - 1):
        emit(rsp_ready=0)
    # A matching output kill wins over ready. Refill on that edge.
    emit(req_valid=1, req_token=12, req_lhs=5, req_rhs=11, kill_valid=1, kill_token=11)
    emit(req_valid=1, req_token=13, flush=1, stall=1)
    emit(req_valid=1, req_token=14, req_lhs=11, req_rhs=11)
    emit(req_valid=1, req_token=15, rst=1, stall=1)
    for _ in range(latency + 1):
        emit()

    for serial in range(100, 1100):
        token = serial | 0x80000000
        emit(req_valid=int(rng.random() < 0.78), req_token=token,
             req_lhs=rng.getrandbits(32), req_rhs=rng.getrandbits(32),
             kill_valid=int(rng.random() < 0.26),
             kill_token=(serial - rng.randrange(12)) | 0x80000000,
             stall=int(rng.random() < 0.23), rsp_ready=int(rng.random() < 0.65),
             flush=int(rng.random() < 0.024), rst=int(rng.random() < 0.013))
    for _ in range(latency + 1):
        emit()
    return frames


class Oracle:
    """Track due times in logical advancement ticks and live tokens in FIFO order."""

    def __init__(self, latency):
        self.latency = latency
        self.ticks = 0
        self.queue = []

    def snapshot(self, frame):
        clear = frame["rst"] or frame["flush"]
        killed_token = frame["kill_token"] if frame["kill_valid"] else None
        visible = [entry for entry in self.queue if entry.token != killed_token]
        head = visible[0] if visible else None
        pending = head if head and head.due <= self.ticks and not clear else None
        advance = not clear and not frame["stall"] and (not pending or frame["rsp_ready"])
        ready = advance and frame["req_token"] != killed_token
        expected = {"req_ready": int(ready), "rsp_valid": int(bool(pending))}
        if pending:
            expected.update(rsp_token=pending.token, rsp_value=pending.value)
        return expected, visible, advance

    def step(self, frame):
        expected, visible, advance = self.snapshot(frame)
        if frame["rst"] or frame["flush"]:
            self.queue = []
            self.ticks = 0
        else:
            self.queue = visible
            if expected["rsp_valid"] and frame["rsp_ready"]:
                self.queue.pop(0)
            if expected["req_ready"] and frame["req_valid"]:
                product = frame["req_lhs"] * frame["req_rhs"] & MASK
                self.queue.append(Transaction(self.ticks + self.latency, frame["req_token"], product))
            if advance:
                self.ticks += 1
        return expected, self.snapshot(frame)[0]


def write_vectors(output, name, frames, latency):
    oracle = Oracle(latency)
    stimulus = []
    rtl_rows = []
    for frame in frames:
        pre, post = oracle.step(frame)
        stimulus += [{"drive": frame, "expect": pre}, {"clocks": ["clk"], "expect": post}]
        for pulse, expected in enumerate((pre, post)):
            flags = [pulse, *(frame[port] for port in FLAG_PORTS)]
            words = [frame[port] for port in WORD_PORTS]
            result = [expected["req_ready"], expected["rsp_valid"]]
            data = [expected.get("rsp_token", 0), expected.get("rsp_value", 0)]
            rtl_rows.append(" ".join([*(str(flag) for flag in flags),
                                      *(f"{word:08x}" for word in words),
                                      *(str(flag) for flag in result),
                                      *(f"{word:08x}" for word in data)]))
    native = output / f"{name}_test.json"
    rtl = output / f"{name}_test.hex"
    native.write_text(json.dumps(stimulus, indent=2) + "\n")
    rtl.write_text("\n".join(rtl_rows) + "\n")
    return native, rtl


def run(command, log, expected_error=None):
    result = subprocess.run(command, cwd=LAB, text=True, capture_output=True)
    combined = result.stdout + result.stderr
    log.write_text(combined)
    if expected_error:
        if result.returncode == 0 or expected_error not in combined:
            raise RuntimeError(f"Expected {expected_error!r} in {log}")
    elif result.returncode != 0:
        raise RuntimeError(f"Command failed, see {log}\n{combined}")
    return combined


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--sylc", default="sylc")
    parser.add_argument("--iverilog", default="iverilog")
    parser.add_argument("--vvp", default="vvp")
    parser.add_argument("--seed", type=lambda value: int(value, 0), default=0x584D554C)
    parser.add_argument("--out", required=True, type=Path)
    args = parser.parse_args()
    output = args.out.resolve()
    output.mkdir(parents=True, exist_ok=True)
    sha = hashlib.sha256((LAB / SOURCE).read_bytes()).hexdigest()
    print(f"seed={args.seed:#x} sha256={sha}", flush=True)
    base = [str(SOURCE), "--top", "KillableMulLo"]

    for width, latency, reason in [
        (31, 3, "WIDTH = 32"), (32, 0, "LATENCY in"), (32, 2, "LATENCY in")
    ]:
        run([args.sylc, "sim", *base, "--param", f"WIDTH={width}", "--param", f"LATENCY={latency}"],
            output / f"reject_{width}_{latency}_test.log", expected_error=reason)
        print(f"rejected WIDTH={width} LATENCY={latency}", flush=True)

    for latency in (1, 3, 6):
        design = f"mul_{latency}"
        bindings = [*base, "--param", "WIDTH=32", "--param", f"LATENCY={latency}"]
        frames = input_frames(latency, args.seed)
        native, vectors = write_vectors(output, design, frames, latency)
        sv = output / f"{design}.sv"
        image = output / f"{design}_test.vvp"
        run([args.sylc, "emit", *bindings, "--out", str(sv)], output / f"{design}_emit_test.log")
        run([args.iverilog, "-g2012", "-s", "mul_test", "-o", str(image), str(TESTBENCH), str(sv)],
            output / f"{design}_compile_test.log")

        native_command = [args.sylc, "sim", *bindings, "--backend", "cpu-ref", "--stimulus"]
        rtl_command = [args.vvp, str(image)]
        run([*native_command, str(native), "--vcd", str(output / f"{design}_native_test.vcd")],
            output / f"{design}_native_test.log")
        rtl_vcd = output / f"{design}_rtl_test.vcd"
        run([*rtl_command, f"+vectors={vectors}", f"+vcd={rtl_vcd}"],
            output / f"{design}_rtl_test.log")
        print(f"LATENCY={latency} PASS {2 * len(frames)} samples per backend", flush=True)

        if latency == 3:
            for wrong_latency in (latency - 1, latency + 1):
                name = f"{design}_expect_{wrong_latency}"
                wrong_native, wrong_vectors = write_vectors(output, name, frames, wrong_latency)
                run([*native_command, str(wrong_native)], output / f"{name}_native_test.log",
                    expected_error="KillableMulLo.rsp_")
                run([*rtl_command, f"+vectors={wrong_vectors}"], output / f"{name}_rtl_test.log",
                    expected_error="Mismatch at row")
                print(f"LATENCY={latency} rejects timing expectation {wrong_latency} in both backends",
                      flush=True)


if __name__ == "__main__":
    main()
