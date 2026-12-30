"""Compare the wired System with synchronous RAM and asynchronous SRAMs."""

import argparse
from collections import Counter, deque
import hashlib
import json
from pathlib import Path
import shutil
import sys

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
from engine_test import Engine, SYSTEM, build, physical, replay
from system_test import BOOT, BANK, UART, RX, bytes_of, masked, store_record

END = BANK + 0x400000
PC = BOOT + 0x1000
PEERS = {"local": ("LocalRamTest", 1), "sram": ("ExternalRamTest", 3)}


def program(host):
    # Compute addresses with the common ADDI/MUL subset.
    def imm(rd, value):
        if host == "p":
            return 0x02800000 | (value & 4095) << 10 | rd
        return (value & 4095) << 20 | rd << 7 | 0x13

    def mul(rd, a, b):
        if host == "p":
            return 0x001c0000 | b << 10 | a << 5 | rd
        return 0x02000033 | b << 20 | a << 15 | rd << 7

    def access(base, reg, offset, size=2, store=False):
        if host == "p":
            return (0xa0 + 4*store + size) << 22 | offset << 10 | base << 5 | reg
        spec = base << 15 | size << 12
        if store:
            return spec | 0x23 | reg << 20 | (offset >> 5) << 25 | (offset & 31) << 7
        return spec | 3 | offset << 20 | reg << 7

    ops = [imm(1, 1024), mul(2, 1, 1), imm(3, -2048), mul(4, 2, 3),
           imm(5, -1027), mul(6, 2, 5), imm(7, 0x45)]
    for lane in range(4):
        ops.extend([imm(8, 0x60 + lane), access(4, 8, lane, 0, True)])
    ops.extend([access(4, 9, 0), access(4, 7, 2, 1, True), access(4, 10, 0),
                access(6, 11, 4),  # status while both peers are unavailable
                0x50000800 if host == "p" else 0x00000463,
                access(6, 12, 0),  # skipped read must never take a byte
                access(6, 13, 0), access(6, 13, 0, 0, True)])
    # Illegal stores with a valid-looking TX payload. They are separate
    # programs because both cores stop on the first precise exception.
    prefix = ops[:7]
    return ops, [prefix + [access(6, 7, off, 0, True)] for off in (1, 4, 1020)]


def require(condition, detail):
    if not condition:
        raise AssertionError(detail)


class Scenario:
    def __init__(self, host, wait):
        from oracle import Dma, Machine
        self.wait = wait
        self.host = host
        self.memory = {BOOT: 0x89abcdef, BOOT+4: 0x33333333, END-4: 0xaabbccdd,
                       BANK-8: 0x11223344, BANK-4: 0, BANK: 0, BANK+4: 0x55555555,
                       PC+0x800: 0x12345678, PC+0x804: 0x9abcdef0, BANK+0x800: 0,
                       BANK+0x804: 0x11223344}
        words, errors = program(host)
        self.programs = [words, *errors]
        for index, code in enumerate(self.programs):
            for n, w in enumerate(code):
                self.memory[PC + index*256 + n*4] = w
        self.initial = self.memory.copy()
        self.jobs = deque([(0, PC+0x800, BANK-4, 2), (1, END-4, BANK+0x800, 1)])
        initial = bytes_of(self.memory | {UART: RX, UART+4: 0})
        self.dma = Dma(initial, channels=2, latency=3)
        q = Machine("la32r" if host == "p" else "rv32", words, pc=PC, memory=initial)
        self.reference = deque(q.step() for _ in range(len(words)-1))
        require(q.pc == PC + len(words)*4, "wrong branch reference")
        self.expected = self.memory.copy()
        self.expected[BOOT] = sum(q.memory[BOOT+i] << (i*8) for i in range(4))
        for _, src, dst, count in self.jobs:
            for i in range(count):
                self.expected[dst + 4*i] = self.memory[src + 4*i]
        self.stats = Counter()
        self.log = []

    def run(self, engine):
        self.case(engine, "copy", PC, len(self.programs[0]))
        self.dma.finish()
        require(not self.reference and not self.jobs, "incomplete workload")
        for index, name in enumerate(("uart-lane", "uart-status", "uart-last"), 1):
            self.case(engine, name, PC + index*256, len(self.programs[index]))
        for name, address in [("below", BOOT-4), ("above", END),
                              ("window-before", UART-4), ("window-past", UART+1024)]:
            self.case(engine, name, address, 1)
        for offset in (0, 4, 1020):
            self.blocked_fetch(engine, UART + offset)
        self.case(engine, "sram-error", PC, 1, inject=True)
        require(self.memory == self.expected, "final memory mismatch")
        require(self.stats["overlap"] and self.stats["rx"] == self.stats["tx"] == 1,
                self.stats)
        require(self.stats["rx_wait"] == self.stats["tx_wait"] == 4, self.stats)

    def blocked_fetch(self, engine, pc):
        start = len(engine.rows)
        for step in range(16):
            x, post = engine.cycle(dict(rst=int(step == 0), boot_pc=pc, stop_pc=0,
                start=0, channel=0, src=0, dst=0, words=0,
                ram_ready=0, ram_rdata=0, ram_err=0, tx_ready=1, rx_valid=1, rx_data=RX),
                self.memory)
            require(not any(x[k] for k in ("fetch", "cmd_valid", "rsp_valid", "retire",
                    "ram_valid", "tx_valid", "rx_ready")), ("device fetch", pc, step, x))
            require(post["fault"] == int(step >= 2) and not post["halted"],
                    ("device fetch fault", pc, step, post))
        self.log.append([start, "device-boot", pc, "fault", start+2, "rx", 0])

    def case(self, engine, name, boot, size, inject=False):
        expected_trap = name.startswith("uart-")
        normal = name == "copy"
        waiting = tx_wait = rx_wait = completed = 0
        cpu = dma = held = None
        errors = retired = 0
        store = None
        for step in range(900):
            t = len(engine.rows)
            job = self.jobs[0] if normal and self.jobs and step else None
            channel, src, dst, words = job or (0, 0, 0, 0)
            pins = dict(rst=int(step == 0), boot_pc=boot, stop_pc=boot+4*size,
                        start=int(job is not None), channel=channel, src=src, dst=dst, words=words,
                        ram_ready=int(waiting == self.wait), ram_rdata=0, ram_err=int(inject),
                        tx_ready=int(tx_wait == 4), rx_valid=int(rx_wait == 4), rx_data=RX)
            x, post = engine.cycle(pins, self.memory)
            require(not post["dma_error"], (name, t, "DMA error"))
            if job and x["ready"]:
                self.dma.start(t, *self.jobs.popleft())
            if x["dma_req"]:
                require(dma is None, (name, t, "DMA overflow"))
                self.dma.request(t, x["dma_id"], x["dma_write"], x["dma_addr"], x["dma_data"])
                dma = (x["dma_addr"], x["dma_write"], 15, x["dma_data"])
            if x["cmd_valid"] and x["cmd_ready"]:
                require(cpu is None, (name, t, "CPU overflow"))
                cpu = (x["cmd_addr"], x["cmd_write"], x["cmd_mask"], x["cmd_data"])
                cpu_id = x["cmd_id"]
                if x["fetch"] and normal:
                    require(self.reference and cpu[0] == self.reference[0]["pc"], (t, cpu))
                if cpu[1]:
                    store = store_record(x, retired)
                if cpu[0] == UART and not cpu[1]:
                    require(normal and self.reference[0]["insn"] == self.programs[0][-2]
                            and self.reference[0]["pc"] == PC+4*(size-2), "premature UART RX")
            self.stats["overlap"] += int(cpu is not None and dma is not None)
            require(x["ram_valid"] + x["tx_valid"] + x["rx_ready"] <= 1, (name, t, x))
            ram = None
            if x["ram_valid"]:
                ram = (physical(x), x["ram_write"], x["ram_mask"], x["ram_wdata"])
                require(normal or inject or expected_trap, (name, t, "unexpected RAM access"))
                require(ram in (cpu, dma), (name, t, "routing", cpu, dma, ram))
                require(not expected_trap or not ram[1], "error wrote to RAM")
            require(held is None or held == ram, (name, t, "stalled RAM changed"))
            if ram and pins["ram_ready"]:
                addr, write, mask, data = ram
                if write and not inject:
                    self.memory[addr] = masked(self.memory[addr], data, mask)
                self.stats[f"bank{int(addr >= BANK)}"] += 1
                self.log.append([t, name, "write" if write else "read", *ram])
            held = ram if ram and not pins["ram_ready"] else None
            waiting = waiting+1 if held else 0
            if x["tx_valid"]:
                require(normal and cpu and cpu[0:2] == (UART, 1) and x["tx_data"] == RX,
                        (name, t, "unauthorized or corrupt TX"))
                self.stats["tx" if pins["tx_ready"] else "tx_wait"] += 1
            else:
                require(not tx_wait, "TX withdrawn")
            if x["rx_ready"]:
                require(normal and cpu and cpu[0:2] == (UART, 0), (name, t, "unauthorized RX"))
                self.stats["rx" if pins["rx_valid"] else "rx_wait"] += 1
            else:
                require(not rx_wait, "RX withdrawn")
            tx_wait = tx_wait+1 if x["tx_valid"] and not pins["tx_ready"] else 0
            rx_wait = rx_wait+1 if x["rx_ready"] and not pins["rx_valid"] else 0
            if x["dma_rsp"]:
                require(dma is not None, "orphan DMA response")
                self.dma.response(t, x["dma_return"], x["dma_value"])
                dma = None
            for i in range(2):
                if post["done"] & (1 << i):
                    self.dma.done(t, i)
            if x["rsp_valid"] and x["rsp_ready"]:
                require(cpu is not None and cpu_id == x["rsp_id"], "wrong CPU response ID")
                errors += x["rsp_err"]
                if x["rsp_err"]:
                    self.log.append([t, name, "error", *cpu])
                    expected = {"uart-lane": (UART, 1, 2, 0x4500),
                                "uart-status": (UART+4, 1, 1, 0x45),
                                "uart-last": (UART+1020, 1, 1, 0x45)}
                    require(not normal and x["rsp_data"] == 0 and
                            cpu == expected.get(name, (boot, 0, 15, 0)),
                            (name, t, "unexpected error", cpu))
                cpu = None
            if x["retire"]:
                if normal:
                    ref = self.reference.popleft()
                    effect = ([store[k] for k in ("byte_addr", "mask", "data")] if store else None)
                    require(not x["trap"] and (x["pc"], x["next_pc"], x["insn"],
                            [x["rd"], x["result"]] if x["rd"] else None, effect) ==
                            tuple(ref[k] for k in ("pc", "next_pc", "insn", "gpr", "store")),
                            (name, t, ref, x))
                else:
                    require(expected_trap and bool(x["trap"]) == (retired == size-1),
                            (name, t, "incorrect retirement", x))
                store = None
                retired += 1
            if post["fault"] or post["halted"]:
                require(bool(post["fault"]) != normal, (name, t, post))
                completed += 1
                if completed >= 3:
                    require(cpu is None and dma is None and not held and not post["busy"]
                            and errors == int(not normal) and (not expected_trap or retired == size),
                            (name, errors, retired))
                    self.log.append([t, name, "finish", retired, errors])
                    return
        raise AssertionError(f"timeout {name}")


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def save_images(path, case, mode):
    images = {"image": {}, "hi": {}, "lo": {}}
    checks = []
    for addr, value in sorted(case.initial.items()):
        word = (addr-BOOT) // 4
        chip = "hi" if addr >= BANK else "lo"
        index = word % (1 << 20)
        images["image"][word] = value
        images[chip][index] = value
        target = f"ram.words[{word}]" if mode == "local" else f"ram.{chip}.words[{index}]"
        checks.append(f"if ({target} !== 32'h{case.expected[addr]:08x}) "
                      f'$fatal(1, "wrong final word at {addr:08x}");')
    for name, image in images.items():
        (path / f"{name}.hex").write_text("".join(f"@{k:x} {v:08x}\n" for k, v in image.items()))
    (path / "check_memory.svh").write_text("\n".join(checks) + "\n")


def replay_saved(source, out, inject):
    import subprocess
    saved = json.loads((source / "capture.json").read_text())
    out.mkdir(parents=True)
    for name, checksum in saved["files"].items():
        path = (source / name).resolve()
        require(path.is_relative_to(source) and digest(path) == checksum, f"stale {name}")
        dest = out / name
        dest.parent.mkdir(exist_ok=True, parents=True)
        shutil.copyfile(path, dest)
    mode = saved["mode"]
    rows = [json.loads(line) for line in (out / "pins.jsonl").read_text().splitlines()]
    require(len(rows) == saved["cycles"], "truncated history")
    if inject:
        peer = out / "memory_test.sv"
        old = "if (ram_mask[lane])" if mode == "local" else "wire [3:0] be_n = ~ram_mask;"
        new = ("if (ram_mask[3-lane])" if mode == "local" else
               "wire [3:0] be_n = ~{ram_mask[0],ram_mask[1],ram_mask[2],ram_mask[3]};")
        text = peer.read_text()
        require(text.count(old) == 1, "missing strobe mutation")
        peer.write_text(text.replace(old, new))
    try:
        replay(out, saved["inputs"], saved["outputs"], rows, memory=PEERS[mode][0])
    except subprocess.CalledProcessError as exc:
        if not inject or not exc.stdout or "wrong RAM data at 0:00000" not in exc.stdout:
            raise
        (out / "detected.log").write_text(exc.stdout)
        print(mode, "reversed byte enables detected at 0x80000000")
        return
    require(not inject, "reversed byte enables escaped detection")
    print(mode, "replayed", len(rows), "cycles")


def run(args):
    args.no_add4 = False
    args.lab = args.lab.resolve()
    args.bindings = (args.bindings or args.lab / "profiles/c").resolve()
    sys.path[:0] = [str(args.lab / "tests"), str(args.lab)]
    root = args.out.resolve()
    root.mkdir(parents=True)
    engine = Engine(args, args.host, root)
    try:
        build(engine.lab, engine.flags, root)
        files = json.loads((root / "rtl.json").read_text())
        for mode, (model, wait) in PEERS.items():
            path = root / mode
            path.mkdir()
            case = Scenario(args.host, wait)
            engine.rows.clear()
            case.run(engine)
            for entry in [*files, "filelist.f"]:
                (path / entry).parent.mkdir(exist_ok=True, parents=True)
                shutil.copyfile(root / entry, path / entry)
            shutil.copyfile(HERE / "memory_test.sv", path / "memory_test.sv")
            save_images(path, case, mode)
            (path / "pins.jsonl").write_text("".join(json.dumps(row)+"\n" for row in engine.rows))
            (path / "transactions.json").write_text(json.dumps(case.log, indent=2))
            capture = dict(host=args.host, mode=mode, cycles=len(engine.rows),
                           cpu=engine.cpu.digest, board=engine.board.digest, stats=case.stats,
                           inputs=engine.inputs, outputs=engine.outputs,
                           files={str(p.relative_to(path)): digest(p)
                                  for p in sorted(path.rglob("*")) if p.is_file()})
            (path / "capture.json").write_text(json.dumps(capture, indent=2))
            replay(path, engine.inputs, engine.outputs, engine.rows, memory=model)
            print(args.host, mode, len(engine.rows), case.stats, flush=True)
    finally:
        engine.cpu.close()
        engine.board.close()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--lab", type=Path, default=SYSTEM.parents[1])
    parser.add_argument("--bindings", type=Path)
    parser.add_argument("--host", choices=["v11", "p"], default="v11")
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--replay", type=Path)
    parser.add_argument("--inject", action="store_true")
    args = parser.parse_args()
    if args.replay:
        replay_saved(args.replay.resolve(), args.out.resolve(), args.inject)
    elif args.inject:
        parser.error("--inject requires --replay")
    else:
        run(args)
