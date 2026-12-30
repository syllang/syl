"""I9 checks for the actual address classifier and two downstream endpoints."""
import argparse
import csv
import hashlib
from pathlib import Path
import subprocess as sp

from test_monitor import drive, fire, payload
import test_sim as sim

UART = 0xbfd00000
END = UART + 0x400000  # inclusive in limi MmioRange.contains
BASE = 0x80000000
EXT = BASE + 0x400000
LIMIT = EXT + 0x400000
BANK = (0x5a3819ef, 0x91de4217)
WORD = 0xaabbcc51
POINTS = (0, BASE-1, BASE, EXT-1, EXT, LIMIT-1, LIMIT, UART-1,
          UART, UART+4, UART+8, UART+0x3f8, UART+0x3ff, UART+0x400,
          END-1, END, END+1, 0xffffffff)


def check_reference(root):
    # limi edf477ab351a471cc0e5e1f3272b2551a2f4f9df. Match immutable inputs
    # rather than silently applying this oracle to a different upstream.
    files = {
        "CoreNSCSCC.scala": "df4901b603577658d22d09b518a55ceef0344dce96f2925d8d2ff0d60678a9b2",
        "components/lsu/AddressGenerationUnit.scala":
            "e8e930d4addd948a962b8741ed546e9a57500db88f55e29cb878a4fef2e11609",
        "components/uart/UartAxiController.scala":
            "e53359535ec09357540e2b0029483c24789a3b67a7de674da02a0af3e923898b",
    }
    for name, digest in files.items():
        assert hashlib.sha256((root / "hw/spinal/parallax" / name).read_bytes()).hexdigest() == digest
        print("reference", digest, name)


def agu(out):
    work = out / "classifier"
    work.mkdir()
    vectors = set(POINTS) | set(range(UART-4, UART+1028)) | set(range(END-8, END+9))
    with (work / "agu_vectors.txt").open("w") as f:
        n = 0
        for addr in sorted(vectors):
            # LD.BU and ST.B with signed offsets, and alignment faults on LD.W.
            for opcode, delta in ((0x2a000000, -17), (0x29000000, 2047), (0x28800000, -2048)):
                insn = opcode | ((delta & 4095) << 10) | 0x22
                err = 3 if opcode == 0x28800000 and addr % 4 else 0
                print(f"{(addr-delta)&0xffffffff:x} {insn:x} {addr:x} {int(UART<=addr<=END)} {err}", file=f)
                n += 1
    sp.run([sim.SYLC, "emit", "--top", "LaExecute", str(sim.ROOT / "cores/parallax/isa.syl"),
            "--out", "agu.sv"], cwd=work, check=True)
    tb = Path(__file__).with_name("agu_boundary_test.sv").resolve()
    sp.run(["iverilog", "-g2012", "-s", "agu_boundary_test", "-o", "run", tb, "agu.sv"],
           cwd=work, check=True)
    log = sp.run(["vvp", "run"], cwd=work, capture_output=True, text=True)
    print(log.stdout, end="")
    log.check_returncode()
    assert f"PASS AGU count={n}" in log.stdout


def generic(dut, addr, write, mask):
    ram = BASE <= addr < LIMIT
    uart = UART <= addr < UART+1024
    tx = write and addr == UART and mask & 1
    rx = not write and addr == UART
    code = 0 if ram or tx or rx or (not write and addr == UART+4) or (
        write and addr == UART and not mask) else 2 if uart else 3
    bank = int(addr >= EXT)
    data = BANK[bank] if ram else 0x6d if rx else 3 if addr == UART+4 else 0
    req = {"aw" if write else "ar": (0x13a, addr, 0, 2, 1)}
    if write:
        req["w"] = (WORD, mask, 1)
    ch = "b" if write else "r"
    effects = 0
    for i in range(35):
        pins = {}
        for name, packet in req.items():
            drive(pins, "bus", name, packet)
        ready = int(i >= 6)
        x = dut.tick(**pins, bus_bready=int(i >= 11), bus_rready=int(i >= 11),
                     ram_ready=ready, ram_rdata=BANK[bank], rx_valid=1, rx_data=0x6d,
                     tx_ready=int(addr != UART or ready))
        for name in list(req):
            if fire(x, "bus", name):
                del req[name]
        if x["ram_valid"]:
            assert ram and x["ram_bank"] == bank and x["ram_word"] == (addr % 0x400000)//4
            assert x["ram_write"] == write and x["ram_mask"] == (mask if write else 15)
            assert not write or x["ram_wdata"] == WORD
            effects += ready
        if x["tx_valid"]:
            assert tx and x["tx_data"] == WORD & 255
            effects += x["tx_ready"]
        if x["rx_ready"]:
            assert rx
            effects += 1
        if x["bus_"+ch+"valid"]:
            expected = (0x13a, code) if write else (0x13a, data, code, 1)
            assert payload(x, "bus", ch) == expected, (hex(addr), expected, x)
        if fire(x, "bus", ch):
            assert not req and effects == int(bool(ram or tx or rx))
            return ("OKAY", "", "SLVERR", "DECERR")[code], effects, 0 if write else data
    raise AssertionError(hex(addr))


def frame(byte):
    return [v for bit in (0, *((byte >> j) & 1 for j in range(8)), 1) for v in [bit]*4]


def product(dut, addr, write, mask, instr=False, pending=None):
    ram = BASE <= addr < LIMIT
    uart = UART <= addr < UART + 1024 and not instr
    status = bool(addr & 4)
    tx = uart and write and not status and mask & 1
    error = not ram and (not uart or (write and not tx))
    bank = int(addr >= EXT)
    data = BANK[bank] if ram else (1 if pending is None else 0x103) if status else pending or 0
    if error or write:
        data = 0
    pins = dict(rx=1, base_in=BANK[0], ext_in=BANK[1])
    p = "i_" if instr else "d_"
    enables = pulses = 0
    for tick in range(18):
        x = dut.tick(**pins, **{p+"valid": int(tick == 0), p+"addr": addr},
                     d_write=int(write), d_mask=mask, d_wdata=WORD)
        assert not x["serial_error"] and x["tx"]
        if not tick:
            assert x[p+"ready"]
        if x["base_en"] or x["ext_en"]:
            enables += 1
            assert ram and (x["base_en"], x["ext_en"]) == (1-bank, bank)
            assert x["ram_addr"] == (addr % 0x400000)//4
            assert x["ram_drive"] == write and x["ram_mask"] == (mask if write else 15)
            assert not write or x["ram_out"] == WORD
        if x["ram_we"]:
            assert ram and write and x["ram_drive"]
            pulses += 1
        if x[p+"rsp_valid"]:
            assert x[p+"rsp_error"] == error and x[p+"rsp_data"] == data, (hex(addr), data, x)
            assert enables == 6*ram and pulses == 3*(ram and write)
            if tx:
                assert [dut.tick(**pins)["tx"] for _ in range(41)] == frame(WORD)+[1]
            return ("ERROR" if error else "OK"), int(bool(ram or tx or (
                uart and not status and not write and pending is not None))), data
    raise AssertionError(hex(addr))


def routes(out, board):
    if board:
        dut = sim.Sim(out, "Peripherals", "soc/parallax/peripherals.syl", DIVISOR=4)
        path, run = "product.csv", product
    else:
        dut = sim.Sim(out, "BoardTarget", "interconnect/target.syl", I=9)
        path, run = "generic.csv", generic
    with (out / path).open("w") as f:
        table = csv.writer(f)
        table.writerow(("byte", "aligned", "port", "operation", "mask", "status", "transfers", "data"))
        def record(byte, write=False, mask=15, **kw):
            addr = byte & ~3
            status, effects, data = run(dut, addr, write, mask, **kw)
            table.writerow((hex(byte), hex(addr), "I" if kw.get("instr") else "D",
                            "W" if write else "R", hex(mask), status, effects, hex(data)))
        for byte in POINTS:
            record(byte)
            record(byte, True, 1 << (byte % 4))
            if board:
                record(byte, instr=True)
        for addr in range(UART, UART+1024, 4):
            record(addr)
        for addr in (BASE, EXT-4, EXT, LIMIT-4, UART, UART+0x3f8, UART+0x3fc, UART+1024):
            for mask in range(16):
                record(addr, True, mask)
        if board:
            # A DECERR-equivalent miss and an instruction fetch must not pop RX.
            for bit in frame(0x9b) + [1]*4:
                dut.tick(rx=bit)
            record(UART+1024)
            record(UART, instr=True)
            record(UART+1020, pending=0x9b)
            record(UART+1016, pending=0x9b)
            record(UART+4)
            record(UART)
    dut.finish()


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--lab", type=Path, default=sim.ROOT)
    parser.add_argument("--limi", type=Path)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--part", choices=["all", "agu", "generic", "product"], default="all")
    args = parser.parse_args()
    sim.ROOT = args.lab.resolve()
    args.out.mkdir(parents=True, exist_ok=True)
    if args.limi:
        check_reference(args.limi)
    if args.part in ("all", "agu"):
        agu(args.out)
    if args.part in ("all", "generic"):
        routes(args.out, False)
    if args.part in ("all", "product"):
        routes(args.out, True)
