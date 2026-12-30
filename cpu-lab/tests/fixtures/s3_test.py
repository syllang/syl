#!/usr/bin/env python3
"""Build S3 raw little-endian RV32 images, controls and architecture oracles."""

import argparse
import hashlib
import json
from pathlib import Path

FIXTURE = Path(__file__).resolve().parents[2] / "fixtures" / "s3.json"
MASK = 0xFFFF_FFFF


def reference(image, start):
    regs = [0] * 32
    counts = [0, 0]
    retired = []
    for order, word in enumerate(image):
        opcode, rd = word & 127, (word >> 7) & 31
        f3, rs1, rs2, f7 = ((word >> shift) & mask for shift, mask in
                            ((12, 7), (15, 31), (20, 31), (25, 127)))
        lhs, rhs = regs[rs1], regs[rs2]
        if opcode == 0x13 and f3 == 0:
            imm = (word >> 20) - (4096 if word >> 31 else 0)
            result = lhs + imm
        elif opcode == 0x33 and (f3, f7) == (0, 0):
            result = lhs + rhs
        elif opcode == 0x33 and (f3, f7) == (0, 1):
            result = lhs * rhs
        elif opcode == 0x0B and (f3, f7) == (0, 0):
            result = int.from_bytes(bytes((a + b) % 256 for a, b in zip(
                lhs.to_bytes(4, "little"), rhs.to_bytes(4, "little")
            )), "little")
        elif opcode == 0x0B and (f3, f7) == (1, 0):
            result = lhs // rhs if rhs else MASK
        elif opcode == 0x0B and f3 == 2 and f7 in (0, 1):
            counts[f7] += 1
            result = lhs + rhs + counts[f7]
        else:
            raise ValueError(f"unexpected S3 encoding {word:08x}")
        if rd:
            regs[rd] = result & MASK
        pc = start + 4 * order
        retired.append(dict(order=order, pc=pc, insn=word, next_pc=pc + 4,
                            gpr=[rd, regs[rd]] if rd else None))
    return dict(retired=retired, cfu_commands=counts)


def build(out):
    fixture = json.loads(FIXTURE.read_text(encoding="ascii"))
    out.mkdir(parents=True)
    for name, config in fixture["profiles"].items():
        words = [int(word, 16) for word in config["program"]]
        binary = b"".join(word.to_bytes(4, "little") for word in words)
        digest = hashlib.sha256(binary).hexdigest()
        oracle = reference(words, fixture["pc"])
        (out / f"{name}.bin").write_bytes(binary)
        (out / f"{name}_test.json").write_text(json.dumps({
            "schema": fixture["schema"],
            "base_pc": fixture["pc"],
            "image_sha256": digest,
            "cycle_limit": fixture["cycle_limit"],
            "defaults": fixture["defaults"],
            "dual": config["dual"],
            "schedules": config["schedules"],
            "observations": config["observations"],
            "oracle": oracle,
        }, indent=2) + "\n", encoding="ascii")
        print(f"{name}: {digest} {len(oracle['retired'])} expected retires, "
              f"CFU command counts={oracle['cfu_commands']}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("out", type=Path, help="new directory for replay inputs")
    build(parser.parse_args().out)
