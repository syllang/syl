"""Reference memory for the core and the bootable RV32IM example."""

from isa_test import MASK

RAM = 0x1000
SIZE = 0x1000
MMIO = 0x1000_0000


class Memory:
    def __init__(self, code: bytes, fetch_fault: int | None = None, *, soc: bool = False):
        self.code = code
        self.fetch_fault = fetch_fault
        self.soc = soc
        self.ram = bytearray(SIZE)
        self.uart = bytearray()
        self.gpio = 0
        self.exit_code: int | None = None
        self.cycle = 0
        self.ready = 1

    def fetch(self, addr: int) -> int | None:
        if addr == self.fetch_fault or addr % 4 or addr + 4 > len(self.code):
            return None
        return int.from_bytes(self.code[addr:addr + 4], "little")

    def transfer(self, addr: int, strobe: int, data: int) -> int | None:
        base = addr & ~3
        if RAM <= addr < RAM + SIZE:
            index = base - RAM
            if not strobe:
                return int.from_bytes(self.ram[index:index + 4], "little")
            for lane in range(4):
                if strobe >> lane & 1:
                    self.ram[index + lane] = data >> (8 * lane) & 255
            return 0
        if not self.soc:
            return None
        if addr < RAM and not strobe:
            return self.fetch(base)
        if addr == MMIO and strobe in (1, 15):
            self.uart.append(data & 255)
        elif addr == MMIO + 4 and not strobe:
            return self.ready
        elif addr == MMIO + 8 and strobe in (1, 15):
            self.gpio = data & 255
        elif addr == MMIO + 8 and not strobe:
            return self.gpio
        elif addr == MMIO + 12 and not strobe:
            return self.cycle & MASK
        elif addr == MMIO + 16 and strobe == 15 and self.exit_code is None:
            self.exit_code = data
        else:
            return None
        return 0
