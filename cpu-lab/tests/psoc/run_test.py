"""Rebuild in a fresh directory. Never modify the source designs."""
import argparse
from hashlib import sha256
import json
from pathlib import Path
import shutil
import subprocess
import sys

sys.path.insert(0, str(Path(__file__).resolve().parent))

from oracle_test import DIGEST, prepare, words

HERE = Path(__file__).resolve().parent
LAB = HERE.parents[1]
SOC = LAB / "soc/parallax"
BOARD = SOC / "board"
MODEL = LAB / "reference/limi/mult_gen_0.sv"


def run(out, *cmd, log=None):
    if not log:
        subprocess.run(cmd, cwd=out, check=True)
        return
    with (out / log).open("w") as f:
        result = subprocess.run(cmd, cwd=out, stdout=f, stderr=subprocess.STDOUT)
    if result.returncode:
        print((out / log).read_text()[-2500:])
        result.check_returncode()


def emit(out, top, target, sources, params, board=False):
    roots = ["--package-root", BOARD] if board else []
    args = [arg for k, v in params.items() for arg in ("--param", f"{k}={v}")]
    run(out, "sylc", "emit", *roots, "--package-root", LAB, "--top", top,
        *args, *sources, "--out", target)


def units(out):
    emit(out, "Peripherals", "bus.sv", [SOC / "peripherals.syl"], {"DIVISOR": 16})
    emit(out, "KillableMulLo", "mul.sv", [BOARD / "packages/mul/killable_mul_lo.syl"],
         {"WIDTH": 32, "LATENCY": 6}, board=True)
    for name, files in (("peripherals_test", ["bus.sv"]),
                        ("ip_test", ["mul.sv", MODEL, HERE / "clock_test.sv"])):
        run(out, "iverilog", "-g2012", "-s", name, "-o", name, HERE / (name+".sv"), *files)
        run(out, "vvp", name)


def candidate(out, board, div, queues, pipeline=0):
    lq, sq = map(int, queues.split("/"))
    mul = (BOARD if board else LAB) / "packages/mul/killable_mul_lo.syl"
    sources = [*sorted((LAB / "cores/parallax").glob("*.syl")),
               LAB / "cores/lsu/lsu.syl", LAB / "cores/lsu/queue.syl", mul]
    params = {"LQ": lq, "SQ": sq}
    if pipeline:
        params["PIPE"] = pipeline
    emit(out, "Parallax", "core.sv", sources, params, board)
    emit(out, "Peripherals", "peripherals.sv", [SOC / "peripherals.syl"], {"DIVISOR": div})
    if board != ("mult_gen_0 " in (out / "core.sv").read_text()):
        raise ValueError("wrong multiplier binding")
    return ["core.sv", "peripherals.sv", SOC / "thinpad_top.sv", HERE / "clock_test.sv"]


def normalize(out):
    # Specialize parameters and fold constant expressions before Vivado.
    for name, top in (("core", "Parallax"), ("peripherals", "Peripherals")):
        run(out, "yosys", "-p",
            f"read_verilog -defer -sv -DSYNTHESIS {name}.sv; hierarchy -top {top}; "
            f"proc; opt; memory_dff; opt; write_verilog -noattr {name}.v", log=f"{name}.log")
    return ["core.v", "peripherals.v", SOC / "thinpad_top.sv", HERE / "clock_test.sv"]


def reference(out, limi, div):
    src = limi / "soc"
    for line in (HERE / "reference_test.sha256").read_text().splitlines():
        digest, name = line.split()
        if sha256((src / name).read_bytes()).hexdigest() != digest:
            raise ValueError(f"reference mismatch {name}")
        if name.endswith(".bin"):
            shutil.copyfile(src / name, out / name)
    clk = (HERE / "clock_test.sv").read_text()
    (out / "pll.sv").write_text(clk.replace("clk_in1", "clk_50M").replace("clk_out1", "clk_cpu"))
    uart = (src / "UartAxiController.v").read_text()
    if uart.count("150000000") != 2:
        raise ValueError("unexpected UART clock parameters")
    (out / "uart.v").write_text(uart.replace("150000000", str(9600 * div)))
    return ["-DSYNTHESIS", "-DREFERENCE", "pll.sv", "uart.v", src / "async.v",
            src / "ram_wrapper.v", src / "CoreNSCSCC.v", src / "thinpad_top.v"]


def check(out, host, expected, mem):
    actual = bytearray(len(mem))
    for line in (out / "memory.hex").read_text().splitlines():
        off, data = [int(x, 16) for x in line.split()]
        if off < 0 or off + 4 > len(mem) or off % 4:
            raise ValueError("invalid dump")
        actual[off:off+4] = words(data)
    if mem != actual:
        off = next(i for i, (a, b) in enumerate(zip(actual, mem)) if a != b)
        raise ValueError(f"SRAM offset {off:#x}: expected {mem[off]:02x}, got {actual[off]:02x}")
    lines = (out / "run.log").read_text().splitlines()
    for label, data in [("RX", host), ("TX", expected)]:
        seen = bytes(int(l.split()[2], 16) for l in lines if l.startswith(label + " "))
        if seen != data:
            raise ValueError(f"{label} differs")
    stats, = (line for line in lines if line.startswith("PASS "))
    return dict(stats=stats, kernel_sha256=DIGEST, memory_sha256=sha256(actual).hexdigest(),
                rx=host.hex(), tx=expected.hex())


def main():
    p = argparse.ArgumentParser()
    p.add_argument("mode", choices=("units", "portable", "board", "reference", "normalized"))
    p.add_argument("--out", required=True, type=Path)
    p.add_argument("--limi", type=Path)
    p.add_argument("--queues", choices=("8/8", "32/16"), default="8/8")
    p.add_argument("--div", type=int, default=15625, choices=(256, 15625))
    p.add_argument("--pipeline", type=int, default=0, choices=(0, 1, 2))
    args = p.parse_args()
    if args.pipeline and args.mode in ("reference", "units"):
        p.error("--pipeline requires a Syl CPU")
    out = args.out.resolve()
    out.mkdir(parents=True)
    if args.mode == "units":
        units(out)
        return
    if not args.limi:
        p.error("--limi must point to the pinned limi tree")
    limi = args.limi.resolve()
    h, t, mem = prepare(limi / "supervisor_la/kernel/kernel.bin", out)
    if args.mode == "reference":
        if args.queues != "8/8":
            p.error("committed RTL has 8/8 queues")
        files = reference(out, limi, args.div)
    else:
        files = candidate(out, args.mode != "portable", args.div, args.queues, args.pipeline)
        if args.mode == "normalized":
            files = normalize(out)
    if args.mode == "reference":
        run(out, "iverilog", "-g2012", "-s", "system_test", "-o", "ref",
            *files, HERE / "system_test.sv", MODEL, log="build.log")
        binary = ["vvp", "ref"]
    else:
        run(out, "verilator", "-j", "2", "--binary", "--timing", "--assert", "-Wno-fatal",
            "--top-module", "system_test", HERE / "system_test.sv", MODEL, *files, log="build.log")
        binary = ["./obj_dir/Vsystem_test"]
    run(out, *binary, f"+div={args.div}", f"+nhost={len(h)}",
        f"+ntx={len(t)}", log="run.log")
    result = check(out, h, t, mem)
    result.update(mode=args.mode, queues=args.queues, divisor=args.div, pipeline=args.pipeline)
    (out / "result.json").write_text(json.dumps(result, indent=2) + "\n")
    print(result["stats"], result["memory_sha256"])


if __name__ == "__main__":
    main()
