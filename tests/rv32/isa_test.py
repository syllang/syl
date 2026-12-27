"""Sequential RV32IM oracle for the example core's terminal-trap environment.

The model fetches its own instruction stream. Only memory and I/O are delegated
to the test environment. See RISC-V Unprivileged ISA, RV32I 2.1 and M 2.0.
https://docs.riscv.org/reference/isa/v20260120/unpriv/rv32.html
https://docs.riscv.org/reference/isa/v20260120/unpriv/m-st-ext.html
"""

from collections.abc import Callable
from dataclasses import dataclass

MASK = 0xFFFF_FFFF
Fetch = Callable[[int], int | None]
# Byte address, lane mask (zero for read), shifted data -> word or access fault.
Transfer = Callable[[int, int, int], int | None]


def signed(value: int, bits: int = 32) -> int:
    sign = 1 << (bits - 1)
    return ((value & (sign * 2 - 1)) ^ sign) - sign


def quotient(a: int, b: int) -> int:
    # Unbounded integers avoid host overflow at INT_MIN / -1. Mask on writeback.
    if not b:
        return -1
    magnitude = abs(a) // abs(b)
    return -magnitude if (a < 0) != (b < 0) else magnitude


def remainder(a: int, b: int) -> int:
    return a - b * quotient(a, b)


ALU: dict[tuple[int, int], Callable[[int, int], int]] = {
    # funct7, funct3
    (0, 0): lambda a, b: a + b,
    (0, 1): lambda a, b: a << (b & 31),
    (0, 2): lambda a, b: signed(a) < signed(b),
    (0, 3): lambda a, b: a < b,
    (0, 4): lambda a, b: a ^ b,
    (0, 5): lambda a, b: a >> (b & 31),
    (0, 6): lambda a, b: a | b,
    (0, 7): lambda a, b: a & b,
    (32, 0): lambda a, b: a - b,
    (32, 5): lambda a, b: signed(a) >> (b & 31),
    (1, 0): lambda a, b: a * b,
    (1, 1): lambda a, b: (signed(a) * signed(b)) >> 32,
    (1, 2): lambda a, b: (signed(a) * b) >> 32,
    (1, 3): lambda a, b: (a * b) >> 32,
    (1, 4): lambda a, b: quotient(signed(a), signed(b)),
    (1, 5): quotient,
    (1, 6): lambda a, b: remainder(signed(a), signed(b)),
    (1, 7): remainder,
}
BRANCH: dict[int, Callable[[int, int], bool]] = {
    0: lambda a, b: a == b,
    1: lambda a, b: a != b,
    4: lambda a, b: signed(a) < signed(b),
    5: lambda a, b: signed(a) >= signed(b),
    6: lambda a, b: a < b,
    7: lambda a, b: a >= b,
}


@dataclass(frozen=True)
class Access:
    addr: int
    wstrb: int
    wdata: int  # Zero for a read.
    rdata: int | None  # None indicates a fault, zero for a successful write.


@dataclass(frozen=True)
class Retire:
    pc: int
    insn: int
    rd: int = 0
    data: int = 0
    trap: int | None = None
    access: Access | None = None


class Machine:
    def __init__(self, fetch: Fetch, transfer: Transfer):
        self.fetch = fetch
        self.transfer = transfer
        self.pc = 0
        self.reg = [0] * 32
        self.halted = False

    def step(self) -> Retire:
        if self.halted:
            raise AssertionError("retirement after terminal trap")
        pc = self.pc
        insn = self.fetch(pc)

        def trap(cause: int, access: Access | None = None) -> Retire:
            self.halted = True
            return Retire(pc, insn or 0, trap=cause, access=access)

        if insn is None:
            return trap(1)
        opcode = insn & 127
        f3, f7 = insn >> 12 & 7, insn >> 25
        rd = insn >> 7 & 31
        a, b = self.reg[insn >> 15 & 31], self.reg[insn >> 20 & 31]
        imm = signed(insn >> 20, 12)
        upper = insn & 0xFFFF_F000
        target = pc + 4
        value = None
        access = None

        if opcode == 0x37:  # LUI
            value = upper
        elif opcode == 0x17:  # AUIPC
            value = pc + upper
        elif opcode == 0x6F:  # JAL
            offset = ((insn >> 31) << 20 | (insn & 0xFF000)
                      | (insn >> 20 & 1) << 11 | (insn >> 21 & 1023) << 1)
            value, target = target, pc + signed(offset, 21)
        elif opcode == 0x67 and f3 == 0:  # JALR
            value, target = target, (a + imm) & ~1
        elif opcode == 0x63 and f3 in BRANCH:
            if BRANCH[f3](a, b):
                offset = ((insn >> 31) << 12 | (insn >> 7 & 1) << 11
                          | (insn >> 25 & 63) << 5 | (insn >> 8 & 15) << 1)
                target = pc + signed(offset, 13)
        elif opcode == 0x33 and (f7, f3) in ALU:
            value = ALU[f7, f3](a, b)
        elif opcode == 0x13:
            if f3 in (1, 5):  # Only the shift forms encode funct7.
                if f7 != 0 and (f7, f3) != (32, 5):
                    return trap(2)
                value = ALU[f7, f3](a, imm & 31)
            else:
                value = ALU[0, f3](a, imm & MASK)
        elif opcode in (0x03, 0x23):
            store = opcode == 0x23
            if f3 not in ((0, 1, 2) if store else (0, 1, 2, 4, 5)):
                return trap(2)
            if store:
                imm = signed(f7 << 5 | rd, 12)
            addr = (a + imm) & MASK
            size = 1 << (f3 & 3)
            if addr % size:
                return trap(6 if store else 4)
            lane = addr % 4
            mask = (1 << (8 * size)) - 1
            strobe = ((1 << size) - 1) << lane if store else 0
            data = (b & mask) << (8 * lane) if store else 0
            word = self.transfer(addr, strobe, data)
            access = Access(addr, strobe, data, word)
            if word is None:
                return trap(7 if store else 5, access)
            if not store:
                raw = word >> (8 * lane) & mask
                value = raw if f3 & 4 else signed(raw, 8 * size)
        elif insn == 0x73:
            return trap(11)
        elif insn == 0x0010_0073:
            return trap(3)
        elif opcode != 0x0F or f3 != 0:  # FENCE ignores reserved fields.
            return trap(2)

        if target % 4:
            return trap(0)
        self.pc = target & MASK
        if value is None or rd == 0:
            return Retire(pc, insn, access=access)
        self.reg[rd] = value & MASK
        return Retire(pc, insn, rd, self.reg[rd], access=access)
