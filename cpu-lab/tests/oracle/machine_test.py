"""Independent 32-bit architectural stepper for the CPU laboratory."""

MASK = (1 << 32) - 1


def signed(value, bits=32):
    sign = 1 << (bits - 1)
    return (value & (sign - 1)) - (value & sign)


def packed_add(a, b):
    return sum((((a >> i) + (b >> i)) & 255) << i for i in range(0, 32, 8))


class Fault(Exception):
    pass


def divide(a, b):
    if not b:
        return -1, a
    q = abs(a) // abs(b)
    if (a < 0) != (b < 0):
        q = -q
    return q, a - q * b


def alu(op, a, b):
    x, y = signed(a), signed(b)
    shift = b & 31
    match op:
        case "add": return a + b
        case "sub": return a - b
        case "slt": return int(x < y)
        case "sltu": return int(a < b)
        case "and": return a & b
        case "or": return a | b
        case "nor": return ~(a | b)
        case "xor": return a ^ b
        case "sll": return a << shift
        case "srl": return a >> shift
        case "sra": return x >> shift
        case "mul": return a * b
        case "mulh": return (x * y) >> 32
        case "mulhu": return (a * b) >> 32
        case "mulhsu": return (x * b) >> 32
        case "div": return divide(x, y)[0]
        case "rem": return divide(x, y)[1]
        case "divu": return divide(a, b)[0]
        case "remu": return divide(a, b)[1]
    raise Fault("illegal")


LA_REG = {
    0x20: "add", 0x22: "sub", 0x24: "slt", 0x25: "sltu",
    0x28: "nor", 0x29: "and", 0x2a: "or", 0x2b: "xor",
    0x2e: "sll", 0x2f: "srl", 0x30: "sra",
    0x38: "mul", 0x39: "mulh", 0x3a: "mulhu",
    0x40: "div", 0x41: "rem", 0x42: "divu", 0x43: "remu",
}
RV_BASE = "add sll slt sltu xor srl or and".split()
RV_M = "mul mulh mulhsu mulhu div divu rem remu".split()


def conditions(a, b):
    return (a == b, a != b, signed(a) < signed(b), signed(a) >= signed(b), a < b, a >= b)


class Machine:
    def __init__(self, isa, words, pc=0, regs=None, memory=None, add4=None, fx=False):
        if isa not in ("rv32", "la32r") or pc & 3 or not 0 <= pc <= MASK:
            raise ValueError("invalid architecture or initial PC")
        self.isa = isa
        self.pc = pc
        self.image = {}
        for i, word in enumerate(words):
            if type(word) is not int or not 0 <= word <= MASK:
                raise ValueError("expected 32-bit instruction")
            self.image[(pc + 4*i) & MASK] = word
        self.regs = [0] * 32
        for index, value in (regs or {}).items():
            if not 0 <= index < 32 or (index == 0 and value):
                raise ValueError("invalid register initialization")
            self.regs[index] = value & MASK
        self.memory = dict(memory or {})
        if any(not 0 <= a <= MASK or not 0 <= b < 256 for a, b in self.memory.items()):
            raise ValueError("invalid memory initialization")
        self.add4 = add4
        self.fx = fx
        self.counts = [0, 0]
        self.halted = False

    def _custom(self, w, rd, a, b):
        if self.add4 and w & self.add4[0] == self.add4[1]:
            return rd, packed_add(a, b)
        if not self.fx:
            return None
        if self.isa == "rv32":
            opcode = w & 0xfe00707f
            ops = (0xb, 0x100b, 0x200b, 0x0200200b)
        else:
            opcode = w & 0xffff8000
            ops = (0xfc000000, 0xfc008000, 0xfc010000, 0xfc018000)
        if opcode == ops[0]:
            return rd, packed_add(a, b)
        if opcode == ops[1]:
            return rd, divide(a, b)[0]
        if opcode in ops[2:]:
            index = ops.index(opcode) - 2
            self.counts[index] = (self.counts[index] + 1) & MASK
            return rd, a + b + self.counts[index]
        return None

    def step(self):
        if self.halted or self.pc not in self.image:
            raise StopIteration
        word = self.image[self.pc]
        record = dict(pc=self.pc, insn=word, kind="retire", gpr=None, trap=None, store=None)
        self.next_pc = self.pc + 4
        self.store = None
        try:
            rd, data = (self._rv if self.isa == "rv32" else self._la)(word)
            if self.next_pc & 3:
                raise Fault("instruction-misaligned")
            if rd:
                self.regs[rd] = data & MASK
                record["gpr"] = [rd, self.regs[rd]]
            if self.store:
                addr, mask, data = self.store
                for offset in range(mask.bit_length()):
                    self.memory[addr + offset] = data >> (8 * offset) & 255
                record["store"] = self.store
            self.pc = self.next_pc & MASK
        except Fault as fault:
            record.update(kind="trap", trap=str(fault))
            self.halted = True
        record["next_pc"] = self.pc
        return record

    def _memory(self, addr, mode, rd, data=None):
        addr &= MASK
        width = 1 << (mode & 3)
        if mode not in ((0, 1, 2) if data is not None else (0, 1, 2, 4, 5)):
            raise Fault("illegal")
        if addr % width:
            raise Fault("store-misaligned" if data is not None else "load-misaligned")
        if data is not None:
            self.store = [addr, (1 << width) - 1, data & ((1 << (8*width)) - 1)]
            return 0, 0
        value = sum(self.memory.get(addr+i, 0) << (8*i) for i in range(width))
        return rd, value if mode & 4 else signed(value, width * 8)

    def _rv(self, w):
        rd, a, b = (w >> 7) & 31, self.regs[w >> 15 & 31], self.regs[w >> 20 & 31]
        if custom := self._custom(w, rd, a, b):
            return custom
        op, f, top = w & 127, w >> 12 & 7, w >> 25
        imm = signed(w >> 20, 12)
        if op == 0x37:
            return rd, w & ~4095
        if op == 0x17:
            return rd, self.pc + (w & ~4095)
        if op == 0x6f:
            j = (w >> 31 << 20) | (w & 0xff000) | (w >> 9 & 0x800) | (w >> 20 & 0x7fe)
            self.next_pc = self.pc + signed(j, 21)
            return rd, self.pc + 4
        if op == 0x67 and f == 0:
            self.next_pc = (a + imm) & ~1
            return rd, self.pc + 4
        if op == 0x63 and f not in (2, 3):
            if conditions(a, b)[f if f < 2 else f-2]:
                offset = ((top & 63) << 5) | (rd & 30) | ((rd & 1) << 11) | (w >> 31 << 12)
                self.next_pc = self.pc + signed(offset, 13)
            return 0, 0
        if op == 3:
            return self._memory(a + imm, f, rd)
        if op == 0x23:
            return self._memory(a + signed(top << 5 | rd, 12), f, 0, b)
        if op == 0x13:
            if f in (1, 5) and top:
                if f == 5 and top == 32:
                    return rd, alu("sra", a, imm)
                raise Fault("illegal")
            return rd, alu(RV_BASE[f], a, imm & MASK)
        if op == 0x33:
            if top in (0, 1):
                return rd, alu((RV_BASE if top == 0 else RV_M)[f], a, b)
            if top == 32 and f in (0, 5):
                return rd, alu("sub" if f == 0 else "sra", a, b)
        if op == 0x0f and f == 0:
            return 0, 0
        if w in (0x73, 0x100073):
            raise Fault("breakpoint" if w >> 20 else "ecall")
        raise Fault("illegal")

    def _la(self, w):
        rd, a, b = w & 31, self.regs[w >> 5 & 31], self.regs[w >> 10 & 31]
        if custom := self._custom(w, rd, a, b):
            return custom
        op = w >> 15
        if op in LA_REG:
            method = LA_REG[op]
            if method in ("div", "rem", "divu", "remu") and not b:
                raise ValueError("LA divide by zero outside profile")
            return rd, alu(method, a, b)
        if op in (0x81, 0x89, 0x91):
            return rd, alu({0x81:"sll", 0x89:"srl", 0x91:"sra"}[op], a, w >> 10)
        if op in (0x54, 0x56):
            raise Fault("breakpoint" if op == 0x54 else "syscall")
        op, u = w >> 22, w >> 10 & 4095
        imm = signed(u, 12)
        if op in (8, 9, 10):
            return rd, alu(("slt", "sltu", "add")[op-8], a, imm & MASK)
        if op in (13, 14, 15):
            return rd, alu(("and", "or", "xor")[op-13], a, u)
        if op in (0xa0, 0xa1, 0xa2, 0xa8, 0xa9):
            return self._memory(a + imm, op - (0xa4 if op >= 0xa8 else 0xa0), rd)
        if 0xa4 <= op <= 0xa6:
            return self._memory(a + imm, op - 0xa4, 0, self.regs[rd])
        if w >> 25 in (10, 14):
            return rd, ((w >> 5 & 0xfffff) << 12) + (self.pc if w >> 25 == 14 else 0)
        op = w >> 26
        delta = signed(w >> 10, 16) * 4
        if op == 19:
            self.next_pc = a + delta
            return rd, self.pc + 4
        if op in (20, 21):
            self.next_pc = self.pc + signed(((w & 1023) << 16) | (w >> 10 & 65535), 26) * 4
            return op - 20, self.pc + 4
        if 22 <= op <= 27:
            if conditions(a, self.regs[rd])[op - 22]:
                self.next_pc = self.pc + delta
            return 0, 0
        raise Fault("illegal")


def frames(machine, limit, hart=0):
    """Generate events/1 reference records. Never take a length from the DUT."""
    import events

    for order in range(limit):
        try:
            row = machine.step()
        except StopIteration as exc:
            raise ValueError(f"image ended before expected order {order}") from exc
        token = f"ref-{hart}-{order}"
        store = None
        if row["store"]:
            addr, mask, data = row["store"]
            store = dict(byte_addr=addr, mask=mask, data=data, logical_store_id=token)
        trap = {"cause": row["trap"]} if row["trap"] else None
        event = events.commit(hart, order, token, row["pc"], row["insn"], row["next_pc"],
                              gpr=row["gpr"], store=store, trap=trap)
        yield events.frame(order, arch=[event])
