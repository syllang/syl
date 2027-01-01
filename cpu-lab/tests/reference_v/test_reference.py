"""Compare architectural stores and the external CFU stream to a stepped ISA model."""
import argparse
import hashlib
from pathlib import Path
import subprocess
import tempfile


BASE = 0x80000000
HERE = Path(__file__).resolve().parent
PROFILES = ("single", "dual", "cfu", "single_add4", "dual_add4_0", "dual_add4_1")


def build_image(folder, cfu):
    binary = folder / "image.bin"
    subprocess.run([
        "clang", "--target=riscv32", "-march=rv32im_zicsr", "-mabi=ilp32",
        "-nostdlib", "-fuse-ld=lld", "-Wl,--oformat=binary,-Ttext=0x80000000",
        *(["-DCFU"] if cfu else []), HERE / "test_program.S", "-o", binary,
    ], check=True)
    data = binary.read_bytes()
    assert len(data) % 4 == 0 and len(data) <= 4096
    with (folder / "image.hex").open("w") as out:
        for i in range(0, len(data), 4):
            print(data[i:i+4][::-1].hex(), file=out)
    return data


def reference(data, profile):
    import unicorn as uc
    from unicorn import riscv_const as rv

    cpu = uc.Uc(uc.UC_ARCH_RISCV, uc.UC_MODE_RISCV32)
    cpu.mem_map(BASE, 8192)
    cpu.mem_write(BASE, data)
    events = []
    commits = []

    def store(cpu, kind, addr, size, value, user):
        assert size == 4
        events.append(f"SW {addr:08x} {value & 0xffffffff:08x}")

    cpu.hook_add(uc.UC_HOOK_MEM_WRITE, store)
    count = index = 0
    pc = BASE
    for step in range(2000):
        current = pc
        opcode = int.from_bytes(cpu.mem_read(pc, 4), "little")

        def reg(shift):
            return rv.UC_RISCV_REG_X0 + ((opcode >> shift) & 31)

        if opcode & 0xfff07fff == 0xbc001073 and profile == "cfu":
            index = cpu.reg_read(reg(15))
            pc += 4
        elif opcode & 0xfe00707f == 0xb:
            a, b = (cpu.reg_read(reg(i)) for i in (15, 20))
            if profile == "cfu" and index >> 31:
                events.append(f"CFU {index & 15:x} {(index >> 16) & 7:x} "
                              f"{opcode:08x} {a:08x} {b:08x}")
                count += 1
                result = (a ^ b) + count
            elif "add4" in profile:
                result = int.from_bytes(bytes((x+y) % 256 for x, y in zip(
                    a.to_bytes(4, "little"), b.to_bytes(4, "little"))), "little")
            else:
                cpu.reg_write(rv.UC_RISCV_REG_MCAUSE, 2)
                cpu.reg_write(rv.UC_RISCV_REG_MEPC, pc)
                pc = cpu.reg_read(rv.UC_RISCV_REG_MTVEC)
                continue
            cpu.reg_write(reg(7), result & 0xffffffff)
            pc += 4
        else:
            cpu.emu_start(pc, BASE + len(data), count=1)
            pc = cpu.reg_read(rv.UC_RISCV_REG_PC)
        commits.append(f"RET {current:08x} {opcode:08x}")
        # GPR-producing opcode classes in this uncompressed test program.
        writes_rd = (opcode & 127) in (0x03, 0x0b, 0x13, 0x17, 0x33, 0x37, 0x67, 0x6f, 0x73)
        if writes_rd and reg(7) != rv.UC_RISCV_REG_X0:
            commits.append(f"WB {reg(7)-rv.UC_RISCV_REG_X0:02x} {cpu.reg_read(reg(7)):08x}")
        if events and events[-1] == "SW 8000102c 00000000":
            return events, commits
    raise RuntimeError("ISA timeout")


def compare(want, got):
    from itertools import zip_longest
    for index, (a, b) in enumerate(zip_longest(want, got)):
        if a != b:
            raise ValueError(f"event {index}: expected {a}, observed {b}")


def run(root, profile, seed):
    folder = root / profile
    if profile == "cfu_disabled":
        folder.mkdir(exist_ok=True)
        (folder / "VexiiRiscv.v").write_bytes((root / "cfu" / "VexiiRiscv.v").read_bytes())
    data = build_image(folder, profile == "cfu")
    expected, commits = reference(data, profile)
    (folder / "oracle.txt").write_text("\n".join(commits + expected) + "\n")
    defs = [f"-DWORDS={len(data)//4}", f"-DSEED={seed}"]
    dual = profile.startswith("dual")
    if dual:
        defs.append("-DDUAL")
    if profile.startswith("cfu"):
        defs.append("-DCFU")
    if "add4" in profile:
        defs.append("-DADD4_1" if profile.endswith("_1") else "-DADD4_0")
    subprocess.run(["iverilog", "-g2012", "-s", "test_device", *defs,
                    "-o", "sim", HERE / "test_device.sv", "VexiiRiscv.v"],
                   check=True, cwd=folder)
    output = subprocess.run(["vvp", "sim"], cwd=folder, capture_output=True,
                            text=True, timeout=30)
    (folder / "rtl.txt").write_text(output.stdout + output.stderr)
    output.check_returncode()
    lines = output.stdout.splitlines()
    compare(commits, [l for l in lines if l.startswith(("RET ", "WB "))])
    compare(expected, [l for l in lines if l.startswith(("SW ", "CFU "))])
    writes = sum(l.startswith("WB ") for l in commits)
    end, = [l for l in lines if l.startswith("END ")]
    cycles, paired, hits, commands, stalls = map(int, end.split()[1:])
    assert (paired > 0) == dual
    assert hits == (16 if "add4" in profile else 0)
    assert commands == (16 if profile == "cfu" else 0)
    assert (stalls > 0) == (profile == "cfu")
    print(f"{profile} {cycles=} {paired=} {hits=} {commands=} {stalls=} "
          f"commits={len(commits)-writes} events={len(expected)} WB={writes} sha256={hashlib.sha256(data).hexdigest()}")


def reject_scalar_add(root, seed):
    """An RTL mutant that propagates carries across byte boundaries must fail."""
    profile = "single_add4"
    original = (root / profile / "VexiiRiscv.v").read_text()
    target = "early0_SimdAddPlugin_logic_wb_payload = early0_SimdAddPlugin_logic_process_rd;"
    replacement = ("early0_SimdAddPlugin_logic_wb_payload = "
                   "early0_SimdAddPlugin_logic_process_rs1 + early0_SimdAddPlugin_logic_process_rs2;")
    assert original.count(target) == 1
    with tempfile.TemporaryDirectory() as scratch:
        folder = Path(scratch) / profile
        folder.mkdir()
        (folder / "VexiiRiscv.v").write_text(original.replace(target, replacement))
        try:
            run(Path(scratch), profile, seed)
        except ValueError as e:
            if "expected WB " not in str(e) or "observed WB " not in str(e):
                raise
            print("Scalar ADD mutant rejected:", e)
        else:
            raise AssertionError("missed ADD4 mutant")


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("run tests without -O")
    parser = argparse.ArgumentParser()
    parser.add_argument("rtl", type=Path)
    parser.add_argument("--seed", default=12345, type=int)
    args = parser.parse_args()
    assert 0 < args.seed <= 65535
    for profile in PROFILES:
        run(args.rtl, profile, args.seed)
    run(args.rtl, "cfu_disabled", args.seed)
    reject_scalar_add(args.rtl, args.seed)
