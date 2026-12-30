"""Architectural reference for the Priv test configuration (IMAFDC, custom doorbell)."""
from collections import defaultdict


def bits(*indices):
    return sum(1 << bit for bit in indices)


def bit(x, offset):
    return x >> offset & 1


def pack(words, size):
    return sum(w << (i * size) for i, w in enumerate(words))


def field(x, low, width, value):
    return (x & ~(((1 << width) - 1) << low)) | (value << low)


class Model:
    def __init__(self, xlen, ext=True):
        self.xlen = xlen
        self.mask = (1 << xlen) - 1
        self.sign = 1 << (xlen - 1)
        self.ext = ext
        self.mode = 3
        self.reg = defaultdict(int)
        self.cfg = [0] * 16
        self.addr = [0] * 16
        self.count = [0, 0, 0]
        self.mmask = bits(1, 3, 5, 7, 8, 11, 12, 13, 14, 17, 18, 19, 20, 21, 22)
        self.smask = bits(1, 5, 8, 13, 14, 18, 19)
        self.pmps = [0x3a0, 0x3a2] if xlen == 64 else list(range(0x3a0, 0x3a4))

    def check(self, mode, address, size, access):
        end = address + (1 << size)
        if end > 1 << 56:
            return False
        prev = 0
        for cfg, bound in zip(self.cfg, self.addr):
            kind = cfg >> 3 & 3
            base, prev = prev, bound * 4
            if kind == 0:
                continue
            if kind == 1:
                limit = bound * 4
            elif kind == 2:
                base = bound * 4
                limit = base + 4
            else:
                length = 8
                while bound & 1:
                    length *= 2
                    bound >>= 1
                base = (bound >> 1) * length
                limit = base + length
            if max(address, base) < min(end, limit):
                if base > address or end > limit:
                    return False
                return (mode == 3 and cfg < 128) or cfg & access == access
        return mode == 3

    def status(self, machine=True):
        state = self.reg[0x300] & (self.mmask if machine else self.smask)
        if state >> 13 & 3 == 3:
            state |= self.sign
        if self.xlen == 64:
            state |= 2 << 32
            if machine:
                state |= 2 << 34
        return state

    def read(self, csr, irq, hart):
        r, x = self.reg, self.xlen
        if csr >> 8 & 3 > self.mode:
            return None
        if csr in (0x300, 0x100):
            return self.status(csr == 0x300)
        if csr == 0x301:
            return ((1 if x == 32 else 2) << (x-2)) | bits(*(ord(k)-65 for k in 'IMAFDCSU'))
        if csr == 0x104:
            return r[0x304] & r[0x303]
        if csr in (0x144, 0x344):
            return (r[0x344] | irq) & (0xaaa if csr == 0x344 else r[0x303])
        if csr in (0x106, 0x306, 0x320, 0x105, 0x305, 0x302, 0x303, 0x304,
                   0x140, 0x141, 0x142, 0x143, 0x340, 0x341, 0x342, 0x343):
            return r[csr]
        if csr == 0x180 and (self.mode == 3 or not bit(r[0x300], 20)):
            return r[csr]
        if csr in (1, 2, 3) and r[0x300] & 0x6000:
            return {1: r[3] % 32, 2: r[3] // 32, 3: r[3]}[csr]
        if csr in self.pmps:
            return pack(self.cfg, 8) >> (32 * (csr - 0x3a0)) & self.mask
        if 0x3b0 <= csr <= 0x3bf:
            return self.addr[csr - 0x3b0]
        if 0xf11 <= csr <= 0xf15 or (csr == 0x310 and x == 32):
            return hart if csr == 0xf14 else 0
        if self.ext and (csr == 0x7c0 or (csr == 0x5c0 and (self.mode == 3 or r[0x7c0]))):
            return r[csr]
        index = csr % 128
        if csr in (0xb00, 0xb02, 0xc00, 0xc01, 0xc02) or (
            x == 32 and csr in (0xb80, 0xb82, 0xc80, 0xc81, 0xc82)
        ):
            if self.mode < 3 and not bit(r[0x306], index):
                return None
            if self.mode == 0 and not bit(r[0x106], index):
                return None
            return (self.count[index] >> (32 if csr & 128 else 0)) & self.mask
        return None

    def write(self, csr, value):
        r = self.reg
        if csr in self.pmps:
            start = (csr - 0x3a0) * 4
            for index in range(start, start + self.xlen // 8):
                if self.cfg[index] < 128:
                    b = value & 0x9f
                    self.cfg[index] = b - 2 if b % 4 == 2 else b
                value >>= 8
        elif 0x3b0 <= csr <= 0x3bf:
            i = csr - 0x3b0
            if self.cfg[i] < 128 and (i == 15 or self.cfg[i+1] & 0x98 != 0x88):
                self.addr[i] = value % (1 << 54)
        elif csr in (1, 2, 3):
            r[3] = {1: (r[3] & 224) | (value & 31), 2: (r[3] & 31) | ((value & 7) << 5),
                    3: value & 255}[csr]
            r[0x300] |= 3 << 13
        elif csr == 0x100:
            r[0x300] = (r[0x300] & ~self.smask) | (value & self.smask)
        elif csr == 0x300:
            r[csr] = value & self.mmask
            if r[csr] >> 11 & 3 == 2:
                r[csr] &= ~(3 << 11)
        elif csr == 0x104:
            r[0x304] = (r[0x304] & ~r[0x303]) | (value & r[0x303])
        elif csr == 0x144:
            if bit(r[0x303], 1):
                r[0x344] = field(r[0x344], 1, 1, bit(value, 1))
        elif csr == 0x180:
            if self.xlen == 32 or value >> 60 in (0, 8):
                r[csr] = value
        elif csr == 0x5c0:
            r[csr] = (r[csr]+1) % (1 << 32)
        elif csr in (0xb00, 0xb02, 0xb80, 0xb82):
            i = csr & 3
            self.count[i] = field(self.count[i], 32 if csr & 128 else 0, self.xlen, value)
        elif csr not in (0x301, 0x310):
            masks = {0x105: -3, 0x305: -3, 0x141: -2, 0x341: -2,
                     0x306: 7, 0x106: 7, 0x320: 5, 0x302: bits(*range(10), 12, 13, 15),
                     0x303: 0x222, 0x304: 0xaaa, 0x344: 0x222, 0x7c0: 1}
            r[csr] = value & masks.get(csr, -1)

    def irq(self, lines):
        r = self.reg
        for destination in (3, 1):
            if destination < self.mode or (self.mode == destination and not bit(r[0x300], destination)):
                continue
            for i in (11, 3, 7, 9, 1, 5):
                if bit(r[0x303], i) == (destination == 1) and bit((lines | r[0x344]) & r[0x304], i):
                    return self.sign | i
        return None

    def step(self, pc, insn, src1, src2, sys, exception, cause, tval, retired,
             boundary, irq, ticks, hart, fp_flags, fp_dirty, *probe):
        r = self.reg
        state, m = r[0x300], self.mode
        out = dict(mode=m, status=self.status(), satp=r[0x180], fence=0, ext_event=0,
                   pmpcfg=pack(self.cfg, 8), pmpaddr=pack(self.addr, 54), frm=r[3] // 32,
                   allow=self.check(*probe), dmode=(state >> 11 & 3) if m == 3 and bit(state, 17) else m)
        self.count[1] = ticks
        reason = self.irq(irq) if boundary else None
        out['interrupt'] = reason is not None
        badaddr = 0
        if reason is None and exception:
            reason = 8+m if cause in (8, 9, 11) and insn == 0x73 else cause
            badaddr = tval
        csr, op, rs = insn >> 20, insn >> 12 & 7, insn >> 15 & 31
        write = op % 4 == 1 or rs != 0
        read = self.read(csr, irq, hart)
        sfence = insn & 0xfe007fff == 0x12000073
        if sys:
            if op % 4:
                ok = read is not None and not (write and csr >> 10 == 3)
            elif insn == 0x30200073:
                ok = m == 3
            elif insn == 0x10200073:
                ok = m == 3 or (m == 1 and not bit(state, 22))
            elif insn == 0x10500073:
                ok = m == 3 or (m == 1 and not bit(state, 21))
            else:
                ok = sfence and (m == 3 or (m == 1 and not bit(state, 20)))
            out['sys_ok'] = ok
            if ok and op % 4:
                out['sys_data'] = read
            if not ok and reason is None:
                reason, badaddr = {0x73: (8+m, 0), 0x100073: (3, pc)}.get(insn, (2, insn))
        out['trap'] = out['redirect'] = reason is not None
        for i, inc in ((0, 1), (2, retired)):
            if not bit(r[0x320], i):
                self.count[i] = (self.count[i] + inc) % (1 << 64)
        if reason is not None:
            deleg = r[0x303 if out['interrupt'] else 0x302]
            dest = 1 if m != 3 and bit(deleg, reason & 63) else 3
            base = dest << 8
            vector = r[base+5]
            offset = 4 * (reason & 63) if out['interrupt'] and vector & 1 else 0
            out.update(reason=reason, badaddr=badaddr, target=((vector & -4)+offset) & self.mask)
            r[base+65], r[base+66], r[base+67] = pc & -2, reason, badaddr
            state = field(state, dest+4, 1, bit(state, dest))
            state = field(state, dest, 1, 0)
            r[0x300] = field(state, 8 if dest == 1 else 11, 1 if dest == 1 else 2, m)
            self.mode = dest
        elif sys and insn in (0x30200073, 0x10200073):
            level = insn >> 28
            out.update(redirect=True, target=r[(level << 8)+65])
            state = field(state, level, 1, bit(state, level+4))
            state |= 1 << (level+4)
            pos, width = (11, 2) if level == 3 else (8, 1)
            self.mode = state >> pos & ((1 << width)-1)
            if self.mode != 3:
                state &= ~(1 << 17)
            r[0x300] = field(state, pos, width, 0)
        elif sys and sfence:
            out.update(fence=1, fence_va=src1, fence_asid=src2)
        elif sys and op % 4 and write:
            if csr in (0x144, 0x344):
                read = self.read(csr, 0, hart)
            value = rs if op > 4 else src1
            if op % 4 == 2:
                value |= read
            if op % 4 == 3:
                value = read & ~value
            self.write(csr, value)
            out['ext_event'] = csr == 0x5c0
        elif fp_dirty and state & 0x6000:
            r[3] |= fp_flags
            r[0x300] |= 0x6000
        return out
