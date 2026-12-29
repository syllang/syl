#!/usr/bin/env python3
"""Link a freestanding RV32IM program and emit the SoC's 4 KiB boot ROM."""

import argparse
from pathlib import Path
import shutil
import struct
import subprocess
import tempfile


HERE = Path(__file__).resolve().parent
ROM_SIZE = 4096


def build(source: Path, output: Path) -> None:
    output.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=output.parent.resolve()) as directory:
        elf = Path(directory) / "firmware.elf"
        binary = Path(directory) / "firmware.bin"
        subprocess.run(
            [
                "clang", "--target=riscv32-unknown-elf", "-march=rv32im", "-mabi=ilp32",
                "-ffreestanding", "-fno-pic", "-fno-stack-protector", "-mno-relax",
                "-msmall-data-limit=0", "-Os", "-Wall", "-Wextra", "-Werror",
                "-I.", "-nostdlib", "-fuse-ld=lld", "-Wl,-T,memory.ld",
                "-Wl,--fatal-warnings,--build-id=none,--image-base=0",
                "start.S", str(source), "-o", str(elf),
            ],
            cwd=HERE,
            check=True,
        )
        subprocess.run(
            ["llvm-objcopy", "-O", "binary", str(elf), str(binary)],
            check=True,
        )
        data = binary.read_bytes()
        if not 0 < len(data) <= ROM_SIZE or len(data) % 4:
            raise ValueError(f"invalid ROM image size: {len(data)} bytes")
        words = struct.iter_unpack("<I", data.ljust(ROM_SIZE, b"\0"))
        image = "".join(f"{word:08x}\n" for word, in words)
        output.mkdir(parents=True, exist_ok=False)
        (output / "firmware.hex").write_bytes(image.encode("ascii"))
        shutil.copyfile(elf, output / "firmware.elf")
        print(f"Boot ROM {len(data)}/{ROM_SIZE} bytes in {output / 'firmware.hex'}")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path, help="new directory for firmware.hex and firmware.elf")
    parser.add_argument("--source", type=Path, default=HERE / "demo.c", help="C file defining main()")
    args = parser.parse_args()
    for tool in ("clang", "ld.lld", "llvm-objcopy"):
        if not shutil.which(tool):
            parser.error(f"{tool} is required on PATH")
    try:
        build(args.source.resolve(), args.output)
    except subprocess.CalledProcessError as error:
        parser.error(f"{error.cmd[0]} failed with exit code {error.returncode}")
    except (OSError, ValueError) as error:
        parser.error(str(error))


if __name__ == "__main__":
    main()
