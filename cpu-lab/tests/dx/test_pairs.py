#!/usr/bin/env python3
"""Run identical public calibration programs on both sides of the DX pairs."""
import argparse
import json
import os
import shutil
from pathlib import Path
import struct
import subprocess
import sys

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parents[1] / "bench/dx"))
from upstream import digest


def run(cwd, *args, output=None):
    if output:
        with (cwd / output).open("w") as stream:
            subprocess.run(args, cwd=cwd, check=True, stdout=stream, timeout=180)
    else:
        subprocess.run(args, cwd=cwd, check=True, timeout=180)


def firmware(work, task):
    path = work / "image.bin"
    if task == "P2":
        # r1=7, r2=-3, r3=r1*r2, r4=r3+r1, r31=marker, branch to self
        words = [0x02801c01, 0x02bff402, 0x001c0823, 0x00100464, 0x029aac1f, 0x50000000]
        path.write_bytes(struct.pack("<6I", *words))
    else:
        x, isa, abi = (32, "rv32imc", "ilp32") if task == "V1" else (64, "rv64ima_zicsr", "lp64")
        run(work, "clang", f"--target=riscv{x}", "-fuse-ld=lld", "-march=" + isa, "-mabi=" + abi,
            "-nostdlib", "-Wl,-Ttext=0x80000000,--oformat=binary", "-o", path,
            HERE / f"test_{task.lower()}.S")
    return path.read_bytes()


def image_hex(work, task, binary):
    if task == "P2":
        text = "".join(f"{w:08x}\n" for w, in struct.iter_unpack("<I", binary))
    else:
        text = binary.ljust(65536, b"\0").hex(" ")
    (work / "image.hex").write_text(text)
    if task in ("V2", "PRIV"):
        (work / "test_image.hex").write_text(text)


def reference(lab, work, task, rtl, binary):
    if task == "P2":
        sys.path.insert(0, str(lab / "tests/reference_p"))
        import run_test
        run_test.compile_core("scala", rtl, work)
        image_hex(work, task, binary)
        run_test.simulate(work, 450, len(binary)//4, "trace.log", queues=False)
        return
    work.mkdir()
    image_hex(work, task, binary)
    defines = ["-DXLEN=32"] if task == "V1" else ["-DXLEN=64", "-DSV39"]
    run(work, "iverilog", "-g2012", "-s", "test_vexii", *defines, "-o", "sim",
        HERE / "test_vexii.sv", rtl / "VexiiRiscv.v")
    run(work, "vvp", "sim", output="trace.log")


def product(lab, work, task, binary, package=None, extra=()):
    work.mkdir()
    image_hex(work, task, binary)
    defines, args = [], []
    if task == "P2":
        top, src, params = "Parallax", "parallax/core.syl", ["LQ=32", "SQ=16"]
        bench, runner = "parallax/core_test.sv", "core_test"
        args = [f"+words={len(binary)//4}", "+goal=5", "+seed=2026", "+inject=0"]
    elif task == "V1":
        top, src, params = "V1", "riscv/v1.syl", ["X=32", "CACHE=false", "DUAL=false"]
        bench, runner = "riscv/test_device.sv", "test_device"
        defines = ["-DXLEN=32", "-DSEED=2026", "-DLAST=65535"]
    else:
        top, src, params = "SystemCore", "privileged/system.syl", ["CACHE=false"]
        bench, runner = "privileged/test_system.sv", "test_system"
    pkg = package or lab
    config = [item for p in [*params, *extra] for item in ("--param", p)]
    run(work, os.getenv("SYLC", "sylc"), "--package-root", pkg, "--top", top, *config,
        pkg / "cores" / src, "--out", "core.sv")
    run(work, "iverilog", "-g2012", "-s", runner, *defines, "-o", "sim",
        "core.sv", lab / "tests" / bench)
    run(work, "vvp", "sim", *args, output="trace.log")


def retire(work, product_side):
    events = []
    for line in (work / "trace.log").read_text().splitlines():
        row = line.split()
        if not row:
            continue
        if row[0] == "R":
            pc, _, rd, data = (int(x, 16) for x in row[1:])
        elif row[0] == "COMMIT":
            if int(row[-1]):
                raise ValueError(f"unexpected LA32R exception {line}")
            pc = int(row[2], 16)
            rd = int(row[4 if product_side else 3])
            data = int(row[5 if product_side else 4], 16) if rd else 0
        elif row[0] == "event":
            if int(row[7], 16):
                continue
            pc, rd, data = (int(row[i], 16) for i in (1, 5, 6))
        else:
            continue
        events.append((pc, rd, data if rd else 0))
        if (rd, data) == (31, 0x6ab):
            return events
    raise ValueError(f"missing completion marker in {work}")


def check(task, events):
    writes = [(rd, value) for _, rd, value in events if rd]
    if task == "P2":
        expected = [(1, 7), (2, 0xfffffffd), (3, 0xffffffeb), (4, 0xfffffff2), (31, 0x6ab)]
    elif task == "V1":
        expected = [(10, 6), (11, 10)]
        for i in range(1, 7):
            expected.extend([(11, 10+3*i), (10, 6-i)])
        expected.append((31, 0x6ab))
        if [pc-0x80000000 for pc, _, _ in events] != [0, 2] + [6, 10, 14]*6 + [18, 26]:
            raise ValueError(f"bad split-word fetch or redirect {events}")
    else:
        writes = [(rd, value) for rd, value in writes if 10 <= rd <= 15 or rd == 31]
        expected = ([(10, 0x321), (12, 13), (13, 0x4700)] if task == "V2" else
                    [(10, 3), (11, 7), (12, 15), (14, 2), (15, 14)])
        expected.append((31, 0x6ab))
    if writes != expected:
        raise ValueError(f"{task} expected {expected}, observed {writes}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--lab", type=Path, default=HERE.parents[1])
    parser.add_argument("--sdk", type=Path, help="use installed product kit and record lock")
    parser.add_argument("--rtl", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    lab = args.lab.resolve()
    product_lab = lab
    if args.sdk:
        sdk = args.sdk.resolve()
        run(sdk, sys.executable, "-IB", sdk / "install.py", "verify", sdk)
        product_lab = sdk / "cpu-lab"
    compiler = Path(shutil.which(os.getenv("SYLC", "sylc"))).resolve()
    if args.sdk and not compiler.is_relative_to(sdk / "bin"):
        raise ValueError("select SDK compiler using SYLC")
    results = {"compiler_sha256": digest(compiler), "sdk_lock_sha256": digest(sdk / "lock.json") if args.sdk else None}
    args.out.mkdir(parents=True)
    for task in ("P2", "V1", "V2", "PRIV"):
        work = args.out.resolve() / task
        work.mkdir()
        binary = firmware(work, task)
        rtl = args.rtl.resolve() / ("V2" if task == "PRIV" else task) / "soc"
        reference(lab, work / "ref", task, rtl, binary)
        product(product_lab, work / "syl", task, binary)
        left = retire(work / "ref", False)
        right = retire(work / "syl", True)
        check(task, left)
        check(task, right)
        if left != right:
            raise ValueError(f"{task} retirement mismatch: {left} vs {right}")
        corrupt = left.copy()
        victim = next(i for i, (_, rd, _) in enumerate(left) if rd in (1, 10))
        pc, rd, val = corrupt[victim]
        corrupt[victim] = (pc, rd, val ^ 1)
        try:
            check(task, corrupt)
        except ValueError as error:
            (work / "negative.log").write_text(str(error) + "\n")
        else:
            raise ValueError(f"{task} accepted corrupt writeback")
        artifacts = [work / "image.bin", work / "ref/trace.log", work / "syl/trace.log",
                     work / "syl/core.sv", work / "negative.log"]
        results[task] = {"retired": len(left), "sha256": {str(p.relative_to(work)): digest(p)
                                                           for p in artifacts},
                         "reference_rtl": digest(rtl / ("CoreNSCSCC.v" if task == "P2" else "VexiiRiscv.v"))}
        print(task, results[task], flush=True)
    (args.out / "calibration.json").write_text(json.dumps(results, indent=2) + "\n")


if __name__ == "__main__":
    main()
