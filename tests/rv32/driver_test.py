"""Drive the emitted RTL one edge at a time and compare with the ISA oracle."""

import ctypes as c
import os
import random
import zlib
from collections import Counter, deque
from pathlib import Path
from typing import Any

from isa_test import Access, Machine, Retire
from memory_test import MMIO, RAM, SIZE, Memory
from programs_test import FIRMWARE, Coverage, Program

# The SoC's default std.uart.UartTx holds each 8N1 bit for 16 clocks.
# Its registered stop bit is followed by an idle cycle before the next start.
UART_BIT_CLOCKS = 16
UART_INTERVAL = 10 * UART_BIT_CLOCKS + 1


class Simulation:
    def __init__(self, library: Path, vcd: Path | None = None, *, native: bool = False):
        self.lib = c.CDLL(str(library))
        self.lib.input_names.restype = self.lib.output_names.restype = c.c_char_p
        self.inputs = self.lib.input_names().decode("ascii").split()
        self.outputs = self.lib.output_names().decode("ascii").split()
        self.stimulus: list[dict[str, object]] | None = [] if native else None
        names = self.inputs + self.outputs

        class Pins(c.Structure):
            __slots__ = ()
            _fields_ = [(name, c.c_uint32) for name in names]

        self.p: Any = Pins()
        self.lib.sim_create.argtypes = [c.c_char_p]
        self.lib.sim_create.restype = c.c_void_p
        self.lib.sim_eval.argtypes = [c.c_void_p, c.POINTER(Pins), c.c_bool]
        self.lib.sim_eval.restype = None
        self.lib.sim_destroy.argtypes = [c.c_void_p]
        self.lib.sim_destroy.restype = None
        self.handle = self.lib.sim_create(os.fsencode(vcd) if vcd else None)

    def evaluate(self, clk: int, *, record: bool = True) -> None:
        self.p.clk = clk
        self.lib.sim_eval(self.handle, c.byref(self.p), record)
        if self.stimulus is not None and record and not clk:
            # A Syl stimulus step with clocks samples after the edge. Split
            # each settled sample and its pulse to compare the same instant.
            drive = {k: getattr(self.p, k) for k in self.inputs if k != "clk"}
            if self.p.rst:
                reset = {k: 0 for k in self.outputs
                         if k.endswith("_valid") or k in ("halted", "retire_trap")}
                self.stimulus.append({"drive": drive, "clocks": ["clk"], "expect": reset})
            else:
                expect = {k: getattr(self.p, k) for k in self.outputs}
                self.stimulus.append({"drive": drive, "expect": expect})
                self.stimulus.append({"clocks": ["clk"]})

    def close(self) -> None:
        self.lib.sim_destroy(self.handle)


def require(ok: bool, message: str) -> None:
    if not ok:
        raise AssertionError(message)


def describe(event: Retire) -> str:
    text = f"pc={event.pc:08x} insn={event.insn:08x} x{event.rd}={event.data:08x}"
    if event.trap is not None:
        text += f" trap={event.trap}"
    if event.access:
        a = event.access
        read = "fault" if a.rdata is None else f"{a.rdata:08x}"
        text += f" addr={a.addr:08x} mask={a.wstrb:x} wr={a.wdata:08x} rd={read}"
    return text


class Driver:
    def __init__(self, dut: Simulation, case: Program, image: bytes, seed: int, stalls: bool,
                 coverage: Coverage | None):
        self.dut, self.p = dut, dut.p
        self.case = case
        self.coverage = coverage
        self.mem = Memory(image, case.fetch_fault, soc=case.name in FIRMWARE)
        # The bus responder updates words on handshakes. The oracle updates
        # a separate byte array solely from reference execution.
        self.words = [0] * (SIZE // 4)
        self.rng = random.Random(seed ^ zlib.crc32(case.name.encode()))
        self.stalls = stalls
        self.reboot = case.name.startswith("reset-")
        self.forced = 0
        self.uart_ready_at = 0
        self.stats: Counter[str] = Counter()
        self.history: deque[str] = deque(maxlen=5)

    def reset(self) -> None:
        self.stats["resets"] += 1
        self.cpu = Machine(self.mem.fetch, self.mem.transfer)
        self.held_i: int | None = None
        self.held_d: tuple[int, int, int] | None = None
        self.fetches: Counter[int] = Counter()
        self.accepted: Access | None = None
        self.age = self.idle = self.halt_cycles = self.divide_wait = 0
        self.p.rst = 1
        self.dut.evaluate(0)
        p = self.p
        require(not (p.retire_valid or p.d_valid or p.halted or p.retire_trap),
                "side effect during reset")
        if not self.mem.soc:
            require(not p.i_valid, "fetch during reset")
        self.dut.evaluate(1)
        p.rst = 0

    def respond(self) -> None:
        p = self.p
        # Drive changing data and asserted faults outside successful transfers.
        p.i_ready = not self.stalls or self.rng.randrange(3) == 0
        p.d_ready = not self.stalls or self.rng.randrange(5) == 0
        p.i_rdata, p.d_rdata = self.rng.getrandbits(32), self.rng.getrandbits(32)
        p.i_fault = p.d_fault = 1
        if self.reboot and self.case.name == "reset-fetch":
            p.i_ready = 0
        if self.reboot and self.case.name == "reset-store":
            p.d_ready = 0
        self.dut.evaluate(0, record=False)
        if p.d_valid and p.d_ready and RAM <= p.d_addr < RAM + SIZE:
            p.d_fault = 0
            p.d_rdata = self.words[(p.d_addr - RAM) // 4]
            # A data fault can prevent issue of a new instruction request.
            self.dut.evaluate(0, record=False)
        if p.i_valid and p.i_addr == self.case.hold_fetch and self.forced < 24:
            self.forced += 1
            p.i_ready = 0
        if p.i_valid and p.i_ready:
            word = self.mem.fetch(p.i_addr)
            if word is not None:
                p.i_rdata, p.i_fault = word, 0

    def check_fetch(self) -> None:
        p = self.p
        if self.held_i is not None:
            require(p.i_valid and p.i_addr == self.held_i,
                    f"dropped or changed stalled fetch {self.held_i:08x}")
        elif p.halted:
            require(not p.i_valid, "new fetch after halt")
        if p.i_valid:
            require(p.i_addr % 4 == 0, f"unaligned fetch {p.i_addr:08x}")
            if p.i_ready:
                self.fetches[p.i_addr] += 1
                self.held_i = None
            else:
                self.stats["i_stalls"] += 1
                self.held_i = p.i_addr

    def check_data(self) -> None:
        p = self.p
        request = (p.d_addr, p.d_wstrb, p.d_wdata)
        if self.held_d is not None:
            require(p.d_valid and request == self.held_d,
                    f"dropped or changed stalled data {self.held_d} -> {request}")
        self.accepted = None
        if not p.d_valid:
            return
        require(not self.cpu.halted, "data request at or after terminal trap")
        if self.mem.soc and p.d_addr == MMIO and p.d_wstrb:
            require(p.d_ready == (self.age >= self.uart_ready_at), "bad UART backpressure")
        if not p.d_ready:
            self.stats["d_stalls"] += 1
            if self.held_i is not None:
                self.stats["simultaneous_stalls"] += 1
            self.held_d = request
            return
        self.held_d = None
        result = None if p.d_fault else (0 if p.d_wstrb else p.d_rdata)
        self.accepted = Access(*request, result)
        self.stats["stores" if p.d_wstrb else "loads"] += 1
        if not self.mem.soc and not p.d_fault and p.d_wstrb:
            index = (p.d_addr - RAM) // 4
            mask = sum(255 << (8 * i) for i in range(4) if p.d_wstrb & (1 << i))
            self.words[index] = (self.words[index] & ~mask) | (p.d_wdata & mask)

    def check_retire(self) -> None:
        p = self.p
        require(p.halted == self.cpu.halted, "halt does not follow terminal retirement")
        require(p.retire_trap or not p.retire_cause, "cause without trap")
        if not p.retire_valid:
            require(not p.retire_trap, "trap without retirement")
            require(self.accepted is None, f"missing WB after {self.accepted}")
            self.idle += 1
            require(self.idle < 1024, "no retirement for 1024 cycles")
            return

        # Each accepted data transaction must retire on the next rising edge.
        self.mem.cycle = self.age - 1
        self.mem.ready = int(self.mem.cycle >= self.uart_ready_at)
        expected = self.cpu.step()
        actual = Retire(p.retire_pc, p.retire_insn, p.retire_rd, p.retire_data,
                        p.retire_cause if p.retire_trap else None, self.accepted)
        if actual != expected:
            raise AssertionError(f"expected {describe(expected)}\n  actual {describe(actual)}")
        if not self.mem.soc:
            require(self.fetches[actual.pc] > 0, "retirement without accepted fetch")
            self.fetches[actual.pc] -= 1
        elif expected.access and expected.access.addr == MMIO:
            self.uart_ready_at = self.mem.cycle + UART_INTERVAL
        if self.coverage is not None:
            self.coverage.observe(actual, self.cpu.pc)
        self.stats["retirements"] += 1
        self.idle = 0
        self.history.append(f"cycle {self.stats['cycles']} {describe(actual)}")
        if self.cpu.halted:
            self.case.check(self.cpu, expected)

    def check_peripherals(self) -> None:
        p = self.p
        require(p.gpio == self.mem.gpio, "GPIO differs from committed writes")
        require(p.exit_valid == (self.mem.exit_code is not None), "host exit timing")
        if p.exit_valid:
            require(p.exit_code == self.mem.exit_code, "host exit data")
        tx = 1
        if self.age < self.uart_ready_at:
            # The first start bit is visible one cycle after the write handshake.
            elapsed = self.age + UART_INTERVAL - self.uart_ready_at - 1
            frame = (1 << 9) | (self.mem.uart[-1] << 1)
            tx = frame >> (elapsed // UART_BIT_CLOCKS) & 1
        require(p.tx == tx, f"UART expected {tx}, observed {p.tx}")

    def reset_due(self) -> bool:
        if not self.reboot:
            return False
        if self.case.name == "reset-fetch":
            return self.held_i is not None and self.age >= 3
        if self.case.name == "reset-store":
            return self.held_d is not None and self.stats["d_stalls"] >= 3
        if self.case.name == "reset-divide":
            if self.cpu.pc == 16 and self.fetches[16]:
                self.divide_wait += 1
            return self.divide_wait == 8
        return self.halt_cycles == 4

    def run(self) -> Counter[str]:
        self.reset()
        p = self.p
        while self.stats["retirements"] < max(10000, len(self.mem.code)):
            self.stats["cycles"] += 1
            if not self.mem.soc:
                self.respond()
            self.dut.evaluate(0)
            self.check_retire()
            if self.mem.soc:
                self.check_peripherals()
            else:
                self.check_fetch()
            self.check_data()
            self.dut.evaluate(1)
            self.age += 1
            if p.halted and self.held_i is None:
                self.halt_cycles += 1
            if self.reset_due():
                self.reboot = False
                self.reset()
            elif self.halt_cycles >= 8 and self.held_i is None:
                require(not self.reboot, "reset scenario never reached its trigger")
                require(self.case.hold_fetch is None or self.forced == 24,
                        "outstanding fetch scenario was not exercised")
                if self.mem.soc:
                    expected = FIRMWARE[self.case.name]
                    require(self.mem.exit_code == expected.exit_code, f"firmware exit {self.mem.exit_code}")
                    require(self.mem.gpio == expected.gpio, "firmware GPIO signature")
                    require(self.mem.uart == expected.uart, f"UART {self.mem.uart!r}")
                else:
                    image = b"".join(word.to_bytes(4, "little") for word in self.words)
                    require(self.mem.ram == image, "final RAM mismatch")
                return self.stats
        raise AssertionError("retirement limit reached before terminal trap")
