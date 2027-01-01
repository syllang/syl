"""Directed checks for precise exceptions, cache maintenance and recovery."""
from argparse import ArgumentParser
from pathlib import Path
import struct
import tempfile
from test_v1 import BASE, compile_rtl, emit, params, simulate


def words(*values):
    return struct.pack(f"<{len(values)}I", *values)


def main(out, seed):
    out.mkdir(parents=True, exist_ok=True)
    tests = 0
    for config, reason in [
        (dict(X=16), "V1 requires XLEN"),
        (dict(X=64, D=True, F=False), "D requires F"),
        (dict(X=32, D=True, F=True), "D requires a 64-bit"),
    ]:
        emit(out, config, reject=reason)
        tests += 1
    nop = 0x13
    brk = 0x100073
    for x in (32, 64):
        for c in (False, True):
            config = params(x, False, c, True, True, True, False)
            compile_rtl(out, config, seed)

            def case(image, cause, offset, value, retired, fault=0, turn=0):
                nonlocal tests
                got, stats = simulate(out, image, fault, turn, f"case{tests}.txt")
                want = ("T", BASE+offset, cause, value)
                assert got[-1] == want, (config, got, want)
                assert [e[1]-BASE for e in got[:-1]] == retired, (config, got)
                assert not any(e[0] == "S" for e in got)
                tests += 1
                return got

            # Disabled M, ADD4, A, F, CSR, bogus shift and reserved branch.
            for ins in [0x02000033, 0x0b, 0x1000202f, 0x53, 0x1073, 0x80001013, 0x2063]:
                case(words(ins), 2, 0, ins, [])
            case(words(0x73), 11, 0, 0, [])
            if x == 32:
                for ins in [0x3003, 0x3023, 0x1b, 0x3b, 0x02001013]:
                    case(words(ins), 2, 0, ins, [])
            # Redirect at a legal interrupt boundary skips a would-be store.
            case(words(nop, 0x2023, brk), 3, 8, BASE+8, [0], turn=4)
            # Loads and stores through an odd address must not reach the bus.
            for ins, cause in [(0x102003, 4), (0x20a3, 6)]:
                case(words(ins), cause, 0, 1, [])
            for ins, cause in [(0x2003, 5), (0x2023, 7)]:
                for fault, extra in [(3, 0), (4, 8)]:
                    case(words(ins), cause+extra, 0, 0, [], fault=fault)
            if c:
                half = bytes.fromhex("0100")
                for fault, cause in [(1, 12), (2, 1)]:
                    case(half+words(nop, brk), cause, 2, BASE+4, [0], fault=fault)
                case(half+words(nop, brk), 3, 6, BASE+6, [0, 2])
                case(bytes.fromhex("00008500"), 2, 0, 0, [])
                case(bytes.fromhex("02908500"), 3, 0, BASE, [])
                # No same-cycle forwarding or WAW. The younger ADDI must
                # read the previous instruction's newly committed x1.
                rows = case(bytes.fromhex("85408500")+words(brk), 3, 4, BASE+4, [0, 2])
                assert rows[1][-1][1] == 2
            else:
                case(words(0x00850001), 2, 0, 0x00850001, [])
                case(words(0x2000ef), 0, 0, BASE+2, [])
                # BNE x0,x0,+2 falls through without a misalignment trap.
                case(words(0x1163, brk), 3, 4, BASE+4, [0])
            case(words(0x6f), 3, 0, BASE, [0], fault=5)
            # Execute at BASE, overwrite its cached ADDI with EBREAK, then
            # FENCE.I and jump back into the same virtual address.
            code = words(0x100093, 0x117, 0x1001b7, 0x7318193, 0xfe312e23,
                         0x100f, 0xfe9ff06f)
            got, _ = simulate(out, code, log=f"case{tests}.txt")
            assert got[-1] == ("T", BASE, 3, BASE), got
            assert got[4] == ("S", BASE, 2, brk), got
            tests += 1
    print(f"PASS {tests} directed tests and configuration rejections")


if __name__ == "__main__":
    parser = ArgumentParser()
    parser.add_argument("--out", type=Path)
    parser.add_argument("--seed", type=int, default=20261230)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as tmp:
        main((args.out or Path(tmp)).resolve(), args.seed)
