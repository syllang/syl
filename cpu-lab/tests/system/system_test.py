"""Two-master SRAM + UART system comparison and pin replay."""

import argparse
from collections import Counter, deque
import hashlib
import json
from pathlib import Path
from random import Random
import sys

sys.path.insert(0, str(Path(__file__).resolve().parent))
from engine_test import Engine, KINDS, SYSTEM, physical

BOOT, BANK, UART = 0x80000000, 0x80400000, 0xbfd00000
RX = 0x95


def program(host, add4):
    if host in ("p0", "p"):
        words = [0x02800c01, 0x02801002, 0x001c0823, 0x00100464]
        if add4:
            words.append(0xfc000865)
        # B +8 must skip a visible write, then consume the previous result.
        words += [0x50000800, 0x02800404, 0x00100486]
        if host == "p":
            def imm(op, value, base, reg):
                return op << 22 | (value & 4095) << 10 | base << 5 | reg

            def mul(rd, a, b):
                return 0x001c0000 | b << 10 | a << 5 | rd

            words += [
                imm(10, 1024, 0, 6), mul(7, 6, 6),
                imm(10, -2048, 0, 8), mul(9, 7, 8),
                imm(0xa6, 256, 9, 4), imm(0xa4, 257, 9, 1),
                imm(0xa2, 256, 9, 10),
                imm(10, -1027, 0, 11), mul(12, 7, 11), imm(0xa4, 0, 12, 10),
            ]
        return words, 1
    words = [0x00300093, 0x00400113, 0x022081b3, 0x00118233]
    if add4:
        words.append(0x0021828b)
    if host == "v0":
        return words, 0
    # Form 2^20, SRAM base (-2048 << 20) and UART (-1027 << 20) using MUL.
    return words + [
        0x40000313, 0x026303b3, 0x80000413, 0x028384b3,
        0x1044a023,  # sw x4, 256(x9)
        0x101480a3,  # sb x1, 257(x9)
        0x1004a503,  # lw x10, 256(x9)
        0x00a50463, 0x00100513,  # beq x10,x10,+8
        0xbfd00593, 0x02b38633, 0x00a60023,  # sb x10, 0(x12)
    ], 1


def bytes_of(memory):
    return {address + i: (word >> (8*i)) & 255
            for address, word in memory.items() for i in range(4)}


def masked(word, data, lanes):
    mask = sum(255 << (8*i) for i in range(4) if lanes >> i & 1)
    return (word & ~mask) | (data & mask)


def store_record(row, order):
    mask = row["cmd_mask"]
    if mask not in (1, 2, 4, 8, 3, 12, 15):
        raise AssertionError(f"noncontiguous store {row}")
    off = (mask & -mask).bit_length() - 1
    return dict(byte_addr=row["cmd_addr"] + off, mask=mask >> off,
                data=(row["cmd_data"] >> (8*off)) & ((1 << (8 * mask.bit_count())) - 1),
                logical_store_id=f"store-{order}")


class Session:
    def __init__(self, args, host, out):
        import events
        from oracle import Bus, Dma, Machine, frames
        self.host = host
        self.out = out
        self.stats = Counter()
        self.events = events
        self.trace = []
        self.history = []
        self.jobs = deque([(0, BOOT + 0x300, BANK + 0x300, 3),
                           (1, BANK + 0x400, BOOT + 0x400, 3),
                           (0, UART, BANK + 0x500, 1),
                           (1, BOOT + 0x500, UART, 1)])
        self.rng = Random(args.seed)
        words, skipped = program(host, not args.no_add4)
        self.stop = BOOT + 4 * len(words)
        self.memory = {BOOT + i * 4: w for i, w in enumerate(words)}
        for _, src, dst, count in self.jobs:
            for base in (src, dst):
                if base != UART:
                    for i in range(-1, count + 1):
                        self.memory[base + 4*i] = self.rng.getrandbits(32)
        self.memory[BOOT + 0x500] = 0x44
        self.memory[BOOT + 0x100] = 0
        image = dict(code=words, memory=self.memory, rx=RX, descriptors=list(self.jobs))
        raw = json.dumps(image, sort_keys=True).encode()
        (out / "image.json").write_bytes(raw)
        self.header = events.header(design=host, image=hashlib.sha256(raw).hexdigest(),
                                    seed=args.seed, model="SystemHost+BoardIo",
                                    config=dict(add4=not args.no_add4), tool="sylc")
        initial = bytes_of(self.memory | {UART: RX})
        machine = Machine("la32r" if host in ("p0", "p") else "rv32", words, pc=BOOT,
                          memory=initial, fx=not args.no_add4)
        reference = list(frames(machine, len(words) - skipped))
        self.fetches = deque(row["arch"][0]["pc"] for row in reference)
        events.write(out / "reference.jsonl", self.header | dict(model="Q"), reference)
        self.expected = self.memory.copy()
        self.expected_tx = []
        for _, src, dst, count in self.jobs:
            for i in range(count):
                value = RX if src == UART else self.memory[src + i*4]
                if dst == UART:
                    self.expected_tx.append(value & 255)
                else:
                    self.expected[dst + i*4] = value
        if host in ("p", "v11"):
            addr = BOOT + 0x100
            self.expected[addr] = sum(machine.memory[addr+i] << (8*i) for i in range(4))
            self.expected_tx.append(machine.memory[UART])
        self.bus, self.dma = Bus(initial), Dma(initial, channels=2, latency=3)
        self.pending = {}
        self.store = None
        self.serial = []
        self.tx_wait = 0
        self.rx = False
        self.hold = None
        self.cycles = 0
        self.drained = 0

    def pins(self):
        job = self.jobs[0] if self.jobs else (0, 0, 0, 0)
        return dict(rst=int(not self.cycles), boot_pc=BOOT, stop_pc=self.stop,
                    start=int(bool(self.cycles and self.jobs)),
                    channel=job[0], src=job[1], dst=job[2], words=job[3],
                    ram_ready=int(self.rng.randrange(4) != 0 and self.cycles > 8), ram_err=0,
                    ram_rdata=0, tx_ready=int(self.tx_wait >= 3),
                    rx_valid=int(not self.rx and self.cycles >= 8), rx_data=RX)

    def observe(self, pins, x, post):
        t, events = self.cycles, self.events
        debug, arch = [], []
        if post["fault"] or post["dma_error"]:
            raise AssertionError(f"cycle {t}: machine fault {post}")
        if pins["start"] and x["ready"]:
            self.dma.start(t, *self.jobs.popleft())
        if x["dma_req"]:
            self.dma.request(t, x["dma_id"], x["dma_write"], x["dma_addr"], x["dma_data"])
            self.begin("dma", x["dma_id"], x["dma_addr"], x["dma_write"], 15, x["dma_data"])
        if x["cmd_valid"] and x["cmd_ready"]:
            addr, data, mask = x["cmd_addr"], x["cmd_data"], x["cmd_mask"]
            write = x["cmd_write"]
            self.bus.request(0, x["cmd_id"], addr, mask if write else 0, data)
            self.begin("cpu", x["cmd_id"], addr, write, mask, data)
            if write:
                if self.store:
                    raise AssertionError("two stores before retirement")
                self.store = store_record(x, self.stats["retired"])
            if x["fetch"]:
                if write or not self.fetches or self.fetches.popleft() != addr:
                    raise AssertionError(f"cycle {t}: wrong fetch address {addr:#x}")
                self.stats["fetch"] += 1
        self.stats["overlap"] += len(self.pending) == 2
        if x["dma_rsp"]:
            self.dma.response(t, x["dma_return"], x["dma_value"])
            self.end("dma", x["dma_return"])
        if x["rsp_valid"] and x["rsp_ready"]:
            if x["rsp_err"]:
                raise AssertionError(f"cycle {t} bus error")
            self.bus.response(0, x["rsp_id"], x["rsp_data"])
            self.end("cpu", x["rsp_id"])
        for i in range(2):
            if post["done"] & (1 << i):
                self.dma.done(t, i)

        if x["ram_valid"] + x["tx_valid"] + x["rx_ready"] > 1:
            raise AssertionError(f"cycle {t}: concurrent effects from one target")
        offer = None
        if x["ram_valid"]:
            addr = physical(x)
            offer = (addr, x["ram_write"], x["ram_mask"], x["ram_wdata"])
            fire = pins["ram_ready"]
        elif x["tx_valid"]:
            offer = (UART, 1, 1, x["tx_data"])
            fire = pins["tx_ready"]
            self.tx_wait += 1
            if fire:
                self.tx_wait = 0
                self.serial.append(x["tx_data"])
        elif x["rx_ready"]:
            offer = (UART, 0, 15, 0)
            fire = pins["rx_valid"]
            if fire:
                self.rx = True
        if self.hold and self.hold != offer:
            raise AssertionError(f"cycle {t} changed stalled target offer {self.hold} -> {offer}")
        self.hold = None
        if offer:
            if fire:
                debug.append(self.depart(*offer))
            else:
                self.hold = offer
                self.stats["uart_wait" if offer[0] == UART else "ram_wait"] += 1
        if x["retire"]:
            token = f'{self.host}-{x["token"]}'
            arch.append(events.commit(0, self.stats["retired"], token, x["pc"], x["insn"],
                                      x["next_pc"], gpr=[x["rd"], x["result"]] if x["rd"] else None,
                                      store=self.store, trap={"cause": "fault"} if x["trap"] else None))
            self.store = None
            self.stats["retired"] += 1
        self.trace.append(events.frame(t, inputs=pins, arch=arch, debug=debug, state=post,
                                       wait="target" if self.hold else None))
        self.cycles += 1
        if post["halted"] and not post["busy"] and not self.jobs and not self.pending:
            self.drained += 1
        return self.drained >= 3

    def begin(self, master, identity, addr, write, mask, data):
        if master in self.pending:
            raise AssertionError("single outstanding limit exceeded")
        self.pending[master] = dict(master=master, id=identity, addr=addr, write=write,
                                    mask=mask, data=data, start=self.cycles)

    def depart(self, addr, write, mask, data):
        matching = [entry for entry in self.pending.values()
                    if entry["addr"] == addr and entry["write"] == write and "fire" not in entry]
        if len(matching) != 1:
            raise AssertionError(f"cycle {self.cycles}: unmatched target transfer {addr:#x}")
        item = matching[0]
        item["fire"] = self.cycles
        master = item["master"]
        if write:
            if addr != UART and mask != item["mask"] or masked(0, item["data"] ^ data, mask):
                raise AssertionError(f"cycle {self.cycles} corrupted store {item}")
            if addr != UART:
                self.memory[addr] = masked(self.memory[addr], data, mask)
        self.stats["device"] += 1
        return self.events.debug(0 if master == "cpu" else 1, f'{master}-{item["start"]}',
                                 "memory", transaction=f'{addr:#x}/{mask:x}/{data:#x}')

    def end(self, master, identity):
        item = self.pending.pop(master)
        if item["id"] != identity or "fire" not in item:
            raise AssertionError(f"cycle {self.cycles} incorrect response {item}")
        self.history.append(item | dict(response=self.cycles))

    def finish(self):
        self.bus.finish()
        self.dma.finish()
        if self.store or self.pending or self.hold or self.fetches or not self.rx:
            raise AssertionError("unmatched work or UART input")
        for key in ["ram_wait", "uart_wait", "overlap"]:
            if not self.stats[key]:
                raise AssertionError(f"missing coverage {key}")
        if self.memory != self.expected or self.serial != self.expected_tx:
            raise AssertionError(f"incorrect memory or UART output {self.serial} != {self.expected_tx}")
        (self.out / "transactions.json").write_text(json.dumps(self.history, indent=2))
        (self.out / "final.json").write_text(json.dumps(dict(memory=self.memory, tx=self.serial)))
        self.events.write(self.out / "actual.jsonl", self.header, self.trace)
        diff = self.events.compare(self.out / "reference.jsonl", self.out / "actual.jsonl",
                                   prefix=self.out / "mismatch")
        if not diff["ok"]:
            raise AssertionError(diff)


def run(args, host):
    out = args.out.resolve() / host
    out.mkdir(parents=True)
    binding = args.bindings / "bindings" / "d.syl"
    digest = hashlib.sha256(binding.read_bytes()).hexdigest()
    session = Session(args, host, out)
    engine = Engine(args, host, out)
    try:
        for _ in range(1000):
            pins = session.pins()
            before, post = engine.cycle(pins, session.memory)
            if session.observe(pins, before, post):
                break
        else:
            raise AssertionError(f"progress timeout {session.stats} {session.pending}")
    finally:
        engine.close()
    session.finish()
    engine.replay()
    if hashlib.sha256(binding.read_bytes()).hexdigest() != digest:
        raise AssertionError("DMA binding changed during simulation or RTL emission")
    report = dict(host=host, cycles=session.cycles, tx=session.serial,
                  dma_binding_sha256=digest,
                  cpu=engine.cpu.digest, io=engine.board.digest, **session.stats)
    (out / "result.json").write_text(json.dumps(report, indent=2))
    print(json.dumps(report), flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--lab", type=Path, default=SYSTEM.parents[1])
    parser.add_argument("--bindings", type=Path)
    parser.add_argument("--host", choices=KINDS)
    parser.add_argument("--seed", type=int, default=20261230)
    parser.add_argument("--no-add4", action="store_true")
    args = parser.parse_args()
    args.bindings = args.bindings or args.lab / "manual"
    sys.path[:0] = [str(args.lab.resolve()), str(args.lab.resolve() / "tests")]
    for host in [args.host] if args.host else KINDS:
        run(args, host)


if __name__ == "__main__":
    main()
