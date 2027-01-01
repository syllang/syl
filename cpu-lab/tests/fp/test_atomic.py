"""Exercise F/D stores, LR/SC and AMO on a single cached physical line."""

from pathlib import Path
import tempfile

from test_core import run, TEST, SYLC


def test_system(tmp):
    run("clang", "--target=riscv64", "-march=rv64imafd_zicsr_zifencei", "-nostdlib",
        "-fuse-ld=lld", "-Wl,-Ttext=0x80000000,--no-relax", TEST / "test_atomic.S",
        "-o", tmp / "program")
    run("llvm-objcopy", "-O", "binary", "-j", ".text", tmp / "program", tmp / "rom")
    image = (tmp / "rom").read_bytes().ljust(1024, b"\0")
    if len(image) > 1024:
        raise ValueError("ROM overflow")
    (tmp / "test_atomic.hex").write_text(
        "".join(image[i:i+8][::-1].hex()+"\n" for i in range(0, 1024, 8)))
    run(SYLC, "--package-root", ".", "--top", "SystemCore", "--param", "F=true",
        "--param", "D=true", "--param", "CACHE=true", "cores/privileged/system.syl",
        "--out", tmp / "system.sv")
    run("iverilog", "-g2012", "-s", "test_atomic", "-o", tmp / "sim",
        tmp / "system.sv", TEST / "test_atomic.sv")
    run("vvp", "sim", cwd=tmp)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as directory:
        test_system(Path(directory))
