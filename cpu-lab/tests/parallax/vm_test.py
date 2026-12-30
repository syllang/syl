"""Independent, byte-addressed LA32R interpreter for the limi profile."""

import argparse
import dataclasses
from pathlib import Path

MASK = 0xFFFFFFFF
BASE = 0x80000000

# Instruction templates are the numeric base words, independently matched
# with masks. A name also identifies the fixture coverage bin.
RR = {
    'add.w': 0x100000, 'sub.w': 0x110000, 'slt': 0x120000, 'sltu': 0x128000,
    'nor': 0x140000, 'and': 0x148000, 'or': 0x150000, 'xor': 0x158000,
    'sll.w': 0x170000, 'srl.w': 0x178000, 'sra.w': 0x180000, 'mul.w': 0x1C0000,
}
SHIFT = {'slli.w': 0x408000, 'srli.w': 0x448000, 'srai.w': 0x488000}
IMM = {'slti': 0x2000000, 'sltui': 0x2400000, 'addi.w': 0x2800000,
       'andi': 0x3400000, 'ori': 0x3800000, 'xori': 0x3C00000}
UPPER = {'lu12i.w': 0x14000000, 'pcaddu12i': 0x1C000000}
MEM = {'ld.b': 0x28000000, 'ld.h': 0x28400000, 'ld.w': 0x28800000,
       'st.b': 0x29000000, 'st.h': 0x29400000, 'st.w': 0x29800000,
       'ld.bu': 0x2A000000, 'ld.hu': 0x2A400000}
BR = {'beq': 0x58000000, 'bne': 0x5C000000, 'blt': 0x60000000,
      'bge': 0x64000000, 'bltu': 0x68000000, 'bgeu': 0x6C000000}
JUMP = {'jirl': 0x4C000000, 'b': 0x50000000, 'bl': 0x54000000}
IDLE = {'idle': 0x6488000}
FORMATS = [(0xFFFF8000, RR | SHIFT | IDLE), (0xFFC00000, IMM | MEM),
           (0xFE000000, UPPER), (0xFC000000, BR | JUMP)]
OPS = {k: v for _, group in FORMATS for k, v in group.items()}


def signed(x, width=32):
    return (x ^ (1 << (width - 1))) - (1 << (width - 1))


def decode(word):
    for mask, group in FORMATS:
        for name, bits in group.items():
            if word & mask == bits:
                return name
    return 'illegal'


@dataclasses.dataclass(frozen=True)
class Step:
    pc: int
    insn: int
    rd: int
    data: int
    target: int
    fault: int


class Machine:
    def __init__(self, image, base=BASE):
        self.pc = base
        self.regs = [0] * 32
        self.mem = {base + n: v for n, v in enumerate(image)}
        self.stores = []
        self.halted = False

    def read(self, addr, size):
        return sum(self.mem.get(addr + i, 0) << (i * 8) for i in range(size))

    def step(self):
        if self.halted:
            raise ValueError("stepping a halted machine")
        pc = self.pc
        w = self.read(pc, 4)
        op = decode(w)
        rd = w & 31
        a = self.regs[(w >> 5) & 31]
        rk = (w >> 10) & 31
        b = self.regs[rk]
        d = self.regs[rd]
        ui = (w >> 10) & 4095
        si = signed(ui, 12)
        hi = ((w >> 5) & 0xfffff) << 12
        delta = signed((w >> 10) & 65535, 16) * 4
        target = pc + 4
        value = fault = 0
        if pc & 3:
            fault = 2
        elif op == 'illegal':
            fault = 1
        elif op == 'idle':
            rd = 0
        elif op in BR:
            rd = 0
            if {'beq': a == d, 'bne': a != d, 'blt': signed(a) < signed(d),
                'bge': signed(a) >= signed(d), 'bltu': a < d, 'bgeu': a >= d}[op]:
                target = pc + delta
        elif op in JUMP:
            value = target
            if op == 'jirl':
                target = a + delta
                if target & 3:
                    fault = 2
            else:
                offset = ((w & 1023) << 16) | ((w >> 10) & 65535)
                target = pc + signed(offset, 26) * 4
                rd = int(op == 'bl')
        elif op in MEM:
            addr = (a + si) & MASK
            size = {'b': 1, 'h': 2, 'w': 4}[op[3]]
            if addr % size:
                fault = 3
            elif op.startswith('ld'):
                value = self.read(addr, size)
                if not op.endswith('u'):
                    value = signed(value, size * 8)
            else:
                rd = 0
                self.stores.append((addr, size, d & ((1 << (8 * size)) - 1)))
                for n in range(size):
                    self.mem[addr + n] = (d >> (8 * n)) & 255
        else:
            value = {
                'add.w': a + b, 'sub.w': a - b, 'slt': signed(a) < signed(b),
                'sltu': a < b, 'nor': ~(a | b), 'and': a & b, 'or': a | b,
                'xor': a ^ b, 'sll.w': a << (b & 31), 'srl.w': a >> (b & 31),
                'sra.w': signed(a) >> (b & 31), 'mul.w': a * b,
                'slli.w': a << rk, 'srli.w': a >> rk, 'srai.w': signed(a) >> rk,
                'slti': signed(a) < si, 'sltui': a < (si & MASK), 'addi.w': a + si,
                'andi': a & ui, 'ori': a | ui, 'xori': a ^ ui,
                'lu12i.w': hi, 'pcaddu12i': pc + hi,
            }[op]
        if fault:
            rd, target = 0, pc
        self.halted = bool(fault or op == 'idle')
        self.pc = target & MASK
        if rd:
            self.regs[rd] = value & MASK
        return Step(pc, w, rd, self.regs[rd], self.pc, fault)


if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('--image', required=True, type=Path)
    parser.add_argument('--steps', type=int, default=300)
    args = parser.parse_args()
    vm = Machine(args.image.read_bytes())
    for n in range(args.steps):
        s = vm.step()
        print(f'COMMIT {n} {s.pc:08x} {s.rd} {s.data:08x} {s.target:08x} {s.fault}')
        if vm.halted:
            break
