"""Assemble directed and reproducible dependency-heavy RV32IM programs."""

import random
import subprocess
import sys
import tempfile
from dataclasses import dataclass, field
from pathlib import Path

sys.dont_write_bytecode = True
from isa_test import MASK, Machine, Retire
from memory_test import Memory


@dataclass(frozen=True)
class Firmware:
    gpio: int
    exit_code: int | None
    cause: int = 3
    uart: bytes = b""
    source: str | None = None


FIRMWARE = {
    "firmware": Firmware(0x54, 0, uart=b"Syl RV32IM 00587354\n"),
    "rom-fault": Firmware(0xa1, None, cause=7, source="fault_test.c"),
    "host-error": Firmware(0xb2, 42, source="exit_test.c"),
    "duplicate-exit": Firmware(0xc3, 0, cause=7, source="duplicate_exit_test.c"),
}


@dataclass(frozen=True)
class Program:
    name: str
    source: str
    cause: int = 3
    signature: dict[int, int] = field(default_factory=dict)
    fetch_fault: int | None = None
    hold_fetch: int | None = None

    def assemble(self, directory: Path) -> bytes:
        binary = directory / f"{self.name}.bin"
        subprocess.run(
            [
                "clang", "--target=riscv32-unknown-elf", "-march=rv32im", "-mabi=ilp32",
                "-mno-relax", "-nostdlib", "-fuse-ld=lld",
                "-Wl,--image-base=0,--oformat=binary,-Ttext=0,--no-relax,--build-id=none",
                "-x", "assembler", "-", "-o", str(binary),
            ],
            input=".text\n.globl _start\n_start:\n" + self.source + "\n",
            text=True,
            check=True,
        )
        image = binary.read_bytes()
        if not image or len(image) % 4:
            raise ValueError(f"invalid RV32IM program size {len(image)}")
        return image

    def check(self, machine: Machine, last: Retire) -> None:
        if last.trap != self.cause:
            raise AssertionError(f"expected cause {self.cause}, got {last}")
        for rd, expected in self.signature.items():
            if machine.reg[rd] != expected & MASK:
                raise AssertionError(f"x{rd} expected {expected:#x}, got {machine.reg[rd]:#x}")


PIPELINE = """
    lui x31, 1
    addi x1, x0, 3
    addi x1, x1, 5
    add x2, x1, x1
    addi x1, x2, -15
    addi x0, x2, 37
    add x3, x0, x1
    sw x2, 0(x31)
    lw x4, 0(x31)
    add x5, x4, x4
    lw x6, 0(x31)
    sw x6, 4(x31)
    lw x7, 4(x31)
    beq x7, x2, 1f
    sw x1, 0(x31)
    .word 0
1:  lw x8, 0(x31)
    addi x8, x0, -1
    add x9, x8, x3
    sw x31, 8(x31)
    lw x10, 8(x31)
    sw x5, 12(x10)
    lw x11, 12(x31)
    sub x12, x1, x11
    mul x12, x12, x11
    div x13, x12, x11
    add x14, x13, x13
    la x15, 2f
    ori x15, x15, 1
    sw x15, 16(x31)
    lw x16, 16(x31)
    jalr x16, 0(x16)
    sw x0, 0(x31)
    .word 0
2:  sub x17, x15, x16
    lw x0, 0(x31)
    lw x18, 0(x31)
    ebreak
"""
MEMORY_CHAIN = """
    lui x31, 1
    li x1, -7
    sw x1, 0(x31)
    li x2, 99
    lw x2, 0(x31)
    mul x2, x2, x2
    sw x2, 4(x31)
    lw x3, 4(x31)
    lw x4, 0(x31)
    div x5, x3, x4
    beq x5, x1, 8
    .word 0
    sb x5, 3(x31)
    lw x6, 0(x31)
    addi x7, x6, 7
    ebreak
"""
LANES = """
    li x31, 0x1800
    li x1, 0x807fff80
    sw x1, -2048(x31)
    lb x2, -2048(x31)
    lbu x3, -2048(x31)
    lb x4, -2047(x31)
    lbu x5, -2047(x31)
    lb x6, -2046(x31)
    lb x7, -2045(x31)
    lh x8, -2048(x31)
    lhu x9, -2048(x31)
    lh x10, -2046(x31)
    lhu x11, -2046(x31)
    sb x3, 2047(x31)
    sb x6, 2046(x31)
    sh x1, 2044(x31)
    fence iorw, iorw
    lw x12, 2044(x31)
    sh x3, 2046(x31)
    sb x5, 2044(x31)
    sb x6, 2045(x31)
    .word 0xffff8f8f
    lw x13, 2044(x31)
    ebreak
"""
BRANCHES = """
    li x1, -1
    li x2, 1
    beq x1, x2, 2
    bne x1, x1, 2
    blt x2, x1, 2
    bge x1, x2, 2
    bltu x1, x2, 2
    bgeu x2, x1, 2
    beq x1, x1, 8
    .word 0
    bne x2, x1, 8
    .word 0
    blt x1, x2, 8
    .word 0
    bge x2, x1, 8
    .word 0
    bltu x2, x1, 8
    .word 0
    bgeu x1, x2, 8
    .word 0
    li x3, 7
1:  add x4, x4, x3
    addi x3, x3, -1
    bne x3, x0, 1b
    jal x5, 2f
    ebreak
2:  add x6, x5, x0
    jalr x0, 0(x5)
"""
# Exercise the discontiguous high immediate fields, including a backward JAL.
OFFSETS = """
    beq x0, x0, 2048
    ebreak
    .org 2048
    jal x1, 0x81000
    .org 0x81800
    auipc x2, 0xfffff
    jal x3, -0x81800
"""
SHIFTS = """
    li x1, -1
    li x2, 63
    sll x3, x1, x2
    srl x4, x3, x2
    sra x5, x3, x2
    slli x6, x4, 31
    srli x7, x3, 31
    srai x8, x3, 31
    slt x9, x3, x0
    sltu x10, x3, x0
    slti x11, x3, -2048
    sltiu x12, x3, -1
    xori x13, x3, -1
    andi x14, x13, -2048
    ori x15, x14, 2047
    addi x16, x1, 1
    xor x17, x13, x15
    or x18, x3, x4
    and x19, x18, x1
    ebreak
"""
M_OPS = "mul mulh mulhsu mulhu div divu rem remu".split()


def multiply_divide() -> str:
    instructions = ["""
        li x1, -2147483648
        li x2, -1
        div x11, x1, x2
        rem x12, x1, x2
        div x13, x1, x0
        rem x14, x1, x0
        divu x15, x1, x0
        remu x16, x1, x0
        li x1, -7
        li x2, 3
        div x17, x1, x2
        rem x18, x1, x2
    """]
    for a, b in [(-2**31, -1), (0, 0), (-7, 0), (7, -3), (-7, 3), (-7, -3),
                 (2**31 - 1, -2**31), (-2**31, -2**31), (-2, -1)]:
        instructions += [f"li x1, {a}", f"li x2, {b}"]
        instructions += [f"{op} x{rd}, x1, x2" for rd, op in enumerate(M_OPS, start=3)]
    return "\n".join(instructions + ["ebreak"])


def directed() -> list[Program]:
    tests = [
        Program("pipeline", PIPELINE, signature={
            0: 0, 1: 1, 5: 32, 7: 16, 9: 0, 12: -992, 13: -31, 14: -62, 17: 9, 18: 16,
        }),
        Program("memory-chain", MEMORY_CHAIN, signature={
            2: 49, 3: 49, 4: -7, 5: -7, 6: 0xf9fffff9, 7: 0xfa000000,
        }),
        Program("lanes", LANES, signature={
            2: -128, 3: 128, 4: -1, 5: 255, 6: 127, 7: -128, 8: -128, 9: 0xff80,
            10: -32641, 11: 0x807f, 12: 0x807fff80, 13: 0x00807fff,
        }),
        Program("branches", BRANCHES, signature={3: 0, 4: 28, 5: 100, 6: 100}),
        Program("offsets", OFFSETS, signature={1: 2052, 2: 0x80800, 3: 0x81808}),
        Program("shifts", SHIFTS, signature={
            3: 1 << 31, 4: 1, 5: -1, 6: 1 << 31, 7: 1, 8: -1, 9: 1, 10: 0,
            11: 1, 12: 1, 13: 0x7fffffff, 14: 0x7ffff800, 15: 0x7fffffff, 16: 0,
            17: 0, 18: 0x80000001, 19: 0x80000001,
        }),
        Program("muldiv", multiply_divide(), signature={
            3: 2, 4: 0, 5: -2, 6: -3, 7: 2, 8: 0, 9: 0, 10: -2,
            11: 1 << 31, 12: 0, 13: -1, 14: 1 << 31, 15: -1, 16: 1 << 31, 17: -2, 18: -1,
        }),
        Program("wrong-path", "jal x1, 12\nsw x0, 0(x0)\n.word 0\naddi x2, x1, 3\nebreak",
                signature={2: 7}, fetch_fault=4, hold_fetch=4),
        Program("halt-pending", "ebreak\nsw x0, 0(x0)", hold_fetch=4),
        Program("fetch-wrap", "jal x1, -4", 1, {1: 4}),
        Program("fetch-reset", "addi x1, x0, 1", 1, {1: 0}, fetch_fault=0),
        Program("fetch-fault", "addi x1, x0, 1\naddi x1, x0, 2", 1, {1: 1}, fetch_fault=4),
    ]
    # Older memory operations must complete and the younger store must be killed.
    prefix = "lui x31, 1\nli x1, 42\nsw x1, 4(x31)\nlw x2, 4(x31)\n"
    for name, instruction, cause in [
        ("branch-align", "beq x1, x2, 2", 0),
        ("jal-align", "jal x1, 2", 0),
        ("jalr-align", "jalr x1, 1(x2)", 0),
        ("illegal", ".word 0", 2),
        ("illegal-r", ".word 0x402090b3", 2),
        ("illegal-shift", ".word 0x02001093", 2),
        ("illegal-load", ".word 0x00003083", 2),
        ("illegal-store", ".word 0x00003023", 2),
        ("illegal-branch", ".word 0x00002063", 2),
        ("illegal-jalr", ".word 0x000010e7", 2),
        ("illegal-csr", ".word 0x300010f3", 2),
        ("illegal-fence-i", ".word 0x0000100f", 2),
        ("break", "ebreak", 3),
        ("lh-align", "lh x0, 1(x31)", 4),
        ("lw-align", "lw x1, 2(x31)", 4),
        ("lh-bad-address", "lh x1, -1(x0)", 4),
        ("load-x0-fault", "lw x0, -4(x0)", 5),
        ("load-fault", "lw x1, -4(x0)", 5),
        ("sh-align", "sh x2, 1(x31)", 6),
        ("sw-align", "sw x2, 2(x31)", 6),
        ("sw-bad-address", "sw x2, -1(x0)", 6),
        ("store-fault", "sw x2, -4(x0)", 7),
        ("ecall", "ecall", 11),
    ]:
        tests.append(Program(name, prefix + instruction + "\nsw x2, 0(x31)\nebreak",
                             cause, {1: 42, 2: 42}))
    reset = "add x3, x1, x2\nlui x31, 1\nli x1, 87\nli x2, 5\ndiv x4, x1, x2\nsw x4, 0(x31)\nebreak"
    for when in ("fetch", "divide", "store", "halt"):
        tests.append(Program(f"reset-{when}", reset, signature={3: 0, 4: 17}))
    return tests


def random_program(seed: int, length: int) -> Program:
    rng = random.Random(seed)
    lines = ["li x31, 0x1800"]  # Keep memory operands inside the separate data RAM.
    lines += [f"li x{i}, {rng.getrandbits(32)}" for i in range(1, 31)]
    recent = [1, 2, 3]
    for _ in range(length):
        rd, a, b = (rng.choice(recent) if rng.randrange(2) else rng.randrange(31)
                    for _ in range(3))
        kind = rng.randrange(10)
        if kind < 3:
            op = rng.choice("add sub sll slt sltu xor srl sra or and".split() + M_OPS)
            line = f"{op} x{rd}, x{a}, x{b}"
        elif kind == 3:
            op = rng.choice("addi slti sltiu xori ori andi".split())
            line = f"{op} x{rd}, x{a}, {rng.randrange(-2048, 2048)}"
        elif kind == 4:
            op = rng.choice(("slli", "srli", "srai"))
            line = f"{op} x{rd}, x{a}, {rng.randrange(32)}"
        elif kind < 8:
            op = rng.choice("lb lh lw lbu lhu sb sh sw".split())
            size = {"b": 1, "h": 2, "w": 4}[op[1]]
            offset = rng.randrange(-32, 32, size)
            line = f"{op} x{rd}, {offset}(x31)"
        elif kind == 8:
            op = rng.choice("beq bne blt bge bltu bgeu".split())
            line = f"{op} x{a}, x{b}, 8"
        else:
            op = rng.choice(("lui", "auipc", "jal"))
            line = f"{op} x{rd}, {8 if op == 'jal' else rng.getrandbits(20)}"
        lines.append(line)
        if op not in ("sb", "sh", "sw") and kind != 8:
            recent = [rd, *recent[:2]]
    return Program("random", "\n".join(lines + ["nop", "ebreak"]))


class Coverage:
    """Count distinct encodings reached at retirement, ignoring operand fields."""

    def __init__(self) -> None:
        self.forms: set[int] = set()
        self.branches: set[tuple[int, bool]] = set()
        self.traps: set[int] = set()

    def observe(self, event: Retire, next_pc: int) -> None:
        if event.trap is not None:
            self.traps.add(event.trap)
            if event.trap not in (3, 11):  # ECALL and EBREAK are valid instructions.
                return
        insn = event.insn
        opcode, f3 = insn & 127, insn >> 12 & 7
        if opcode == 0x63:
            fallthrough = (event.pc + 4) & MASK
            self.branches.add((f3, next_pc != fallthrough))
        if opcode in (0x17, 0x37, 0x6F):
            self.forms.add(opcode)
        elif opcode == 0x73:
            self.forms.add(insn)
        elif opcode == 0x33 or (opcode == 0x13 and f3 in (1, 5)):
            self.forms.add(insn & 0xFE00_707F)  # Include funct7.
        else:
            self.forms.add(insn & 0x707F)  # Opcode and funct3.

    def check(self) -> None:
        if len(self.forms) != 40 + 8:
            raise AssertionError(f"expected 48 RV32IM encodings, reached {len(self.forms)}")
        if len(self.branches) != 6 * 2:
            raise AssertionError(f"missing branch outcomes, observed {self.branches}")
        if self.traps != {0, 1, 2, 3, 4, 5, 6, 7, 11}:
            raise AssertionError(f"incomplete trap coverage, observed {self.traps}")


def check_corpus() -> None:
    """Exercise the compiler-generated instruction stream without requiring the RTL."""
    target = Path(__file__).resolve().parents[2] / "target"
    target.mkdir(exist_ok=True)
    coverage = Coverage()
    with tempfile.TemporaryDirectory(dir=target) as work:
        for case in directed():
            memory = Memory(case.assemble(Path(work)), case.fetch_fault)
            cpu = Machine(memory.fetch, memory.transfer)
            for _ in range(1024):
                event = cpu.step()
                coverage.observe(event, cpu.pc)
                if cpu.halted:
                    case.check(cpu, event)
                    break
            else:
                raise AssertionError(f"{case.name} did not reach a terminal trap")
    coverage.check()
    print("PASS RV32IM reference corpus, 48 encodings, 12 branch outcomes, 9 trap causes")


if __name__ == "__main__":
    check_corpus()
