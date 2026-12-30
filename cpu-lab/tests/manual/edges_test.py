"""Drive installation boundaries directly, including collisions and wrong-path kills."""
from pathlib import Path
import argparse
import sys

sys.path.insert(0, str(Path(__file__).resolve().parent))
from replay_test import LAB, Native, stage


def check(row, **wanted):
    got = {key: row[key] for key in wanted}
    assert got == wanted, (wanted, got)


def p0(sim):
    sim.tick(rst=1)
    check(sim.tick(valid=1, tag=1, mul=1, lhs=21, rhs=3), ready=1)
    check(sim.tick(valid=1, tag=2, alu=5), ready=1)
    check(sim.tick(valid=1, tag=3, add4_en=1, lhs=0x7fff80ff, rhs=0x01018101),
          ready=1, result_valid=1, result_tag=2, result=5)
    # Product beats a simultaneous ADD4 completion. The pending ADD4
    # backpressures the next ALU issue and the host must retry.
    check(sim.tick(valid=1, tag=4, alu=8), ready=0, result_valid=1, result_tag=1, result=63)
    check(sim.tick(valid=1, tag=4, alu=8), ready=1, result_valid=1, result_tag=3, result=0x80000100)
    check(sim.tick(valid=1, tag=5, mul=1, lhs=6, rhs=7), result_valid=1, result_tag=4, result=8)
    check(sim.tick(flush=1), result_valid=0, ready=0)
    for _ in range(4):
        check(sim.tick(), result_valid=0)
    check(sim.tick(valid=1, tag=6, cfu0=1, lhs=10, rhs=2), ready=1)
    check(sim.tick(cmd_ready0=0), cmd_valid0=1, result_valid=0)
    check(sim.tick(cmd_ready0=1), cmd_valid0=1, result_valid=0)
    check(sim.tick(respond0=1), count0=1, result_valid=1, result_tag=6, result=13)
    check(sim.tick(valid=1, tag=7, cfu1=1, lhs=10, rhs=2), ready=1)
    check(sim.tick(cmd_ready1=1, respond1=1, local_reset0=1),
          cmd_valid1=1, count0=1, result_valid=1, result_tag=7, result=13)
    check(sim.tick(), count0=0, count1=1, result_valid=0)


def v0(sim):
    sim.tick(rst=1)
    check(sim.tick(insn0=11, insn1=11, lhs=0xffffffff, rhs=0x01010101, lhs1=3, rhs1=4),
          add0=1, add1=0, sum0=0, sum1=0)
    # Cancel a speculative count before it can expose a command, then
    # replay the same instruction with a different dynamic identity.
    cmd = dict(insn0=0x200b, start=1, lhs=12, rhs=9)
    check(sim.tick(tag=8, **cmd), ready=1)
    check(sim.tick(flush=1, cmd_ready0=1), cmd_valid0=0, done=0)
    check(sim.tick(tag=9, **cmd), count0=0, ready=1)
    check(sim.tick(cmd_ready0=0), cmd_valid0=1, done=0)
    check(sim.tick(cmd_ready0=1, respond0=1), cmd_valid0=1, done=1, done_tag=9, value=22)
    check(sim.tick(), count0=1, count1=0)
    # A command already advertised survives local reset. Its delayed
    # response drains silently, leaving the other counter untouched.
    check(sim.tick(insn0=0x0200200b, start=1, tag=10), ready=1)
    check(sim.tick(), cmd_valid1=1)
    check(sim.tick(local_reset1=1), cmd_valid1=1)
    check(sim.tick(cmd_ready1=1), cmd_valid1=1)
    check(sim.tick(respond1=1), done=0)
    check(sim.tick(), count0=1, count1=0, done=0)
    check(sim.tick(insn0=0x100b, start=1, tag=11, lhs=123, rhs=5), ready=1)
    for step in range(38):
        check(sim.tick(freeze=int(3 <= step < 9)), done=0)
    check(sim.tick(), done=1, done_tag=11, value=24)
    check(sim.tick(), done=0)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--compare-c", action="store_true",
                        help="also check installed profiles/c V11Units with a C-capable SYLC")
    args = parser.parse_args()
    if not __debug__:
        raise RuntimeError("Checks require Python assertions")
    units = dict(LATENCY=3, ADD0=True, ADD1=False, CFU0=True, CFU1=True)
    for top, params, run in [
        ("V0Units", units, v0),
        ("V11Units", units, v0),
        ("P0Execute", dict(LATENCY=3), p0),
    ]:
        folder = args.out.resolve() / top
        cmd = stage(folder, top, params)
        with Native(folder, top, cmd) as sim:
            run(sim)
        if top == "V0Units":
            reference = (sim.inputs, sim.outputs, sim.steps)
        elif top == "V11Units":
            assert (sim.inputs, sim.outputs, sim.steps) == reference
        sim.replay()
        print(top, "passed", len(sim.steps) // 2, "cycles")

    if args.compare_c:
        folder = args.out.resolve() / "C"
        folder.mkdir()
        profile = LAB / "profiles/c"
        cmd = ["--package-root", str(profile), "--package-root", str(LAB),
               str(profile / "bindings/v11.syl"), "--top", "V11Units"]
        for key, value in units.items():
            cmd.extend(["--param", f"{key}={str(value).lower()}"])
        with Native(folder, "V11Units", cmd) as sim:
            v0(sim)
        assert (sim.inputs, sim.outputs, sim.steps) == reference
        print("C V11Units matched manual ports and outputs for", len(sim.steps) // 2, "cycles")


if __name__ == "__main__":
    main()
