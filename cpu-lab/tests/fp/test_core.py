"""Assemble and execute machine-mode F/D cases on V1 + Priv + FpPort."""

import os
from pathlib import Path
import subprocess
import tempfile

LAB = Path(__file__).resolve().parents[2]
TEST = LAB / "tests/fp"
SYLC = os.getenv("SYLC", "sylc")


def run(*args, cwd=LAB):
    subprocess.run(args, cwd=cwd, check=True)


def test_core(tmp, x, double, dual):
    arch = f"rv{x}imf{'d' if double else ''}c_zicsr"
    print(arch, "dual" if dual else "single", flush=True)
    elf = tmp / "program"
    binary = tmp / "program.bin"
    rtl = tmp / "design.sv"
    run("clang", f"--target=riscv{x}", f"-march={arch}", "-nostdlib", "-fuse-ld=lld",
        "-Wl,--image-base=0,-Ttext=0,--no-relax", TEST / "test_program.S", "-o", elf)
    run("llvm-objcopy", "-O", "binary", "-j", ".text", elf, binary)
    content = binary.read_bytes()
    if len(content) > 1024:
        raise ValueError("ROM overflow")
    image = content.ljust(1024, b"\0")
    (tmp / "test_program.hex").write_text(
        "".join(image[i:i+4][::-1].hex()+"\n" for i in range(0, 1024, 4)))
    run(SYLC, "--package-root", ".", "--top", "FpV1", "--param", f"X={x}",
        "--param", f"D={str(double).lower()}", "--param", f"DUAL={str(dual).lower()}",
        "cores/fp/v1.syl", "--out", rtl)
    run("iverilog", "-g2012", "-s", "test_core", f"-DXLEN={x}", *(["-DDOUBLE"] if double else []),
        "-o", tmp / "sim", rtl, TEST / "test_core.sv")
    run("vvp", "sim", cwd=tmp)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as work:
        path = Path(work)
        for profile in [(64, True, True), (32, False, False), (64, False, True)]:
            test_core(path, *profile)
        bad = subprocess.run([SYLC, "sim", "--package-root", ".", "--top", "FpPort", "--param",
                              "X=32", "--param", "D=true", "cores/fp/port.syl"],
                              cwd=LAB, capture_output=True, text=True)
        if not bad.returncode or "64-bit data port" not in bad.stderr:
            raise RuntimeError("RV32+D rejection missing: " + bad.stderr)
        print("PASS rejected RV32+D on narrow memory")
