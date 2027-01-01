"""Generate one program per ISA and compare every RTL retirement against Unicorn."""
from argparse import ArgumentParser
from itertools import product, zip_longest
from pathlib import Path
import json
import os
import random
import runpy
import subprocess
import tempfile

import unicorn as uc
from unicorn import riscv_const as rv

HERE = Path(__file__).resolve().parent
LAB = Path(os.getenv("LAB", HERE.parents[1]))
SYLC = os.getenv("SYLC", "sylc")
BASE = 0x80000000


def challenge(x, m, seed):
    rng = random.Random(seed)
    ops = "add sub sll slt sltu xor srl sra or and".split()
    immediate = "addi slti sltiu xori ori andi".split()
    if x == 64:
        ops += "addw subw sllw srlw sraw".split()
    multiply = "mul mulh mulhsu mulhu div divu rem remu".split()
    if x == 64:
        multiply += "mulw divw divuw remw remuw".split()
    if m:
        ops += multiply
        for a, b in [(-(1 << (x-1)), -1), (-(1 << 31), -1), (-1, 0), (7, -3), (-7, 3)]:
            yield f"li x10,{a}"
            yield f"li x11,{b}"
            for op in multiply:
                yield f"{op} x12,x10,x11"
    for i in range(1, 32):
        yield f"li x{i},{rng.getrandbits(x)}"
    for op in (ops + immediate) * 5:
        a, b, d = (rng.randrange(32) for _ in range(3))
        operand = f"x{b}" if op in ops else rng.randrange(-2048, 2048)
        yield f"{op} x{d},x{a},{operand}"
    for op in ("slli", "srli", "srai"):
        yield f"{op} x25,x26,{x-1}"
    yield "ebreak"


def assemble(folder, x, m, c, add4, seed):
    src = (HERE / "test_program.S").read_text()
    prog = folder / "test_vector.S"
    prog.write_text(src + "\n".join(challenge(x, m, seed)) + "\n")
    march = f"rv{x}i" + "m"*m + "c"*c + "_zifencei"
    args = ["clang", f"--target=riscv{x}", f"-march={march}", "-nostdlib", "-fuse-ld=lld",
            "-mabi=ilp32" if x == 32 else "-mabi=lp64", "-Wl,--oformat=binary,-Ttext=0x80000000",
            "-o", folder / "program.bin", prog]
    if c:
        args.append("-DENABLE_C")
    if add4:
        args.append("-DENABLE_ADD4")
    subprocess.run(args, check=True)
    return (folder / "program.bin").read_bytes()


def reference(image, x):
    cpu = uc.Uc(uc.UC_ARCH_RISCV, uc.UC_MODE_RISCV32 if x == 32 else uc.UC_MODE_RISCV64)
    cpu.mem_map(BASE, 65536)
    cpu.mem_write(BASE, image)
    pc = BASE
    stores = []
    events = []

    def store(cpu, kind, addr, size, value, user):
        stores.append(("S", addr, size.bit_length()-1, value % (1 << (size*8))))

    cpu.hook_add(uc.UC_HOOK_MEM_WRITE, store)
    regs = [0]*32
    for _ in range(10000):
        start = pc
        i = int.from_bytes(cpu.mem_read(pc, 4), "little")
        if i & 3 != 3:
            i &= 65535
        if i in (0x9002, 0x100073):
            events.append(("T", pc, 3, pc))
            return events
        if i & 0xfe00707f == 0xb:
            a, b = (regs[(i >> k) & 31] for k in (15, 20))
            value = sum((((a >> k)+(b >> k)) & 255) << k for k in range(0, 32, 8))
            cpu.reg_write(rv.UC_RISCV_REG_X0 + ((i >> 7) & 31), value)
            pc += 4
        else:
            cpu.emu_start(pc, BASE+len(image), count=1)
            pc = cpu.reg_read(rv.UC_RISCV_REG_PC)
        regs = list(cpu.reg_read_batch([rv.UC_RISCV_REG_X0+i for i in range(32)]))
        events.extend(stores)
        stores.clear()
        events.append(("R", start, i, regs))
    raise RuntimeError("oracle timeout")


def params(x, m, c, cache, predict, dual, add4):
    return dict(X=x, M=m, C=c, CACHE=cache, PREDICT=predict, DUAL=dual, ADD4=add4)


def emit(folder, config, reject=None):
    args = [SYLC, "emit", "--package-root", LAB, LAB/"cores/riscv/v1.syl",
            "--top", "V1", "--out", folder/"v1.sv"]
    for k, v in config.items():
        args.extend(["--param", f"{k}={str(v).lower()}"])
    proc = subprocess.run(args, capture_output=True, text=True)
    (folder/"emit.log").write_text(proc.stderr)
    if reject:
        if proc.returncode:
            assert reject in proc.stderr, proc.stderr
        else:
            subprocess.run(["iverilog", "-g2012", "-s", "V1", "-o", "test_bad", "v1.sv"], cwd=folder, check=True, capture_output=True)
            bad = subprocess.run(["vvp", "test_bad"], cwd=folder, capture_output=True, text=True)
            assert reject in bad.stdout+bad.stderr, bad
    elif proc.returncode:
        raise RuntimeError(proc.stderr)


def compile_rtl(folder, config, seed):
    emit(folder, config)
    with (folder/"compile.log").open("w") as log:
        subprocess.run(["iverilog", "-g2012", "-s", "test_device", "-o", "test_sim",
                        "-DLAST=65535", f"-DXLEN={config['X']}", f"-DSEED={seed}",
                        HERE/"test_device.sv", "v1.sv"], cwd=folder, check=True, stderr=log)


def simulate(folder, image, fault=0, turn=0, log="rtl.txt", fast=False):
    words = image.ljust(65536, b"\0")
    (folder/"image.hex").write_text("\n".join(f"{b:02x}" for b in words) + "\n")
    proc = subprocess.run(["vvp", "test_sim", f"+FAULT={fault}", f"+TURN={turn}", *(["+FAST"] if fast else [])],
                          cwd=folder, capture_output=True, text=True, timeout=30)
    (folder/log).write_text(proc.stdout + proc.stderr)
    if proc.returncode:
        raise RuntimeError(proc.stdout[-800:] + proc.stderr)
    events = []
    regs = [0]*32
    for line in proc.stdout.splitlines():
        op, *fields = line.split()
        if op == "END":
            return events, dict(zip(("cycles", "pairs", "predictions", "misses", "hits",
                                     "fetches", "stalls"), map(int, fields)))
        if op in ("R","T","S"):
            a, b, *rest = [int(v, 16) for v in fields]
            if op == "R":
                rd, value = rest
                regs[rd] = value
                events.append((op, a, b, regs.copy()))
            elif op == "S":
                events.append((op, a, b, rest[0] % (1 << (8 << b))))
            else:
                events.append((op, a, b, rest[0]))
    raise RuntimeError(proc.stdout[-800:])


def check(folder, config, seed, architecture_only=False, verify_extension=False):
    folder.mkdir(exist_ok=True)
    if verify_extension:
        # Check the package actually being compiled, including an overlay
        # selected with LAB. The checker itself belongs to the test kit.
        checker = runpy.run_path(str(HERE.parents[1]/"cores/riscv/lane_check.py"))
        report = checker["verify"](LAB, config, SYLC)
        (folder/"lane_check.json").write_text(json.dumps(report, indent=2)+"\n")
    image = assemble(folder, config["X"], config["M"], config["C"], config["ADD4"], seed)
    expected = reference(image, config["X"])
    (folder/"oracle.json").write_text(json.dumps(expected))
    compile_rtl(folder, config, seed)
    actual, stats = simulate(folder, image)
    for idx, (a, b) in enumerate(zip_longest(expected, actual)):
        if a != b:
            raise AssertionError(f"{folder}, event {idx} expected {a}, observed {b}")
    if architecture_only:
        return dict(config=config, events=len(actual), **stats)
    assert stats["stalls"] and stats["misses"]
    assert bool(stats["hits"]) == config["CACHE"]
    assert bool(stats["predictions"]) == config["PREDICT"]
    if not config["DUAL"]:
        assert not stats["pairs"]
    elif config["C"] or config["CACHE"]:
        assert stats["pairs"]
    return dict(config=config, events=len(actual), **stats)


def main(out, seed, full, architecture_only):
    out.mkdir(exist_ok=True, parents=True)
    runs = []
    for x in [32, 64]:
        points = product([False, True], repeat=5) if full else [
            (True, True, True, True, True), (False, False, False, False, False),
            (True, False, True, False, True), (False, True, False, True, True)]
        for fields in points:
            config = params(x, *fields, add4=fields[1])
            stats = check(out/f"case{len(runs)}", config, seed, architecture_only,
                          verify_extension=full)
            runs.append(stats)
            print(stats, flush=True)
    (out/"results.json").write_text(json.dumps(dict(seed=seed, runs=runs), indent=2)+"\n")


if __name__ == "__main__":
    parser = ArgumentParser()
    parser.add_argument("--out", type=Path)
    parser.add_argument("--seed", type=int, default=20261230)
    parser.add_argument("--full", action="store_true")
    parser.add_argument("--architecture-only", action="store_true")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as tmp:
        main((args.out or Path(tmp)).resolve(), args.seed, args.full, args.architecture_only)
