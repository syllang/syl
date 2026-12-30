"""Two independently resettable stateful units and LSU under one ROB head."""
import argparse
from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parent))
from test_sim import Simulation
from test_lsu import RAM, UART


def run(sim):
    def cycle(tickets=(0, 0, 0), offers=(0, 0, 0), results=(0, 0, 0), drains=(0, 0),
              **pins):
        out = sim.tick(**pins)
        for names, expected in [
            (("mem_grant", "grant0", "grant1"), tickets),
            (("cmd_valid", "cmd0", "cmd1"), offers),
            (("done", "done0", "done1"), results),
            (("drained0", "drained1"), drains),
        ]:
            assert tuple(out[k] for k in names) == expected, (sim.cycle-1, pins, names, expected, out)
        return out

    mem, left, right = (1, 0, 0), (0, 1, 0), (0, 0, 1)
    dual = (1, 1, 0)
    for _ in range(5):
        cycle(valid_mem=1, tag=3, a=UART, device=1)
        cycle(valid0=1, tag=4, a=5, b=6)
        cycle(valid1=1, tag=5, a=7, b=8)
        cycle(head_valid=1, head=2, accept0=1, accept1=1, cmd_ready=1)
        cycle(head_valid=1, head=3, flush=1, accept0=1, accept1=1, cmd_ready=1)
        assert cycle()["idle"]

    cycle(valid_mem=1, tag=10, wr=1, a=RAM, b=0xdeadbeef)
    cycle(results=mem, valid0=1, tag=11, a=5, b=6)
    cycle(tickets=mem, head_valid=1, head=10, valid1=1, tag=12, a=7, b=8)
    cycle(tickets=left, offers=dual, head_valid=1, head=11)
    for i in range(23):
        out = cycle(offers=dual, head_valid=1, head=11, accept1=1, a=i, b=i)
        assert (out["cmd_addr"], out["cmd_data"], out["cmd_write"]) == (RAM, 0xdeadbeef, 1)
        assert (out["token0"], out["lhs0"], out["rhs0"]) == (11, 5, 6)
    cycle(offers=dual, accept0=1)
    cycle(offers=mem, cmd_ready=1, reply=1)
    out = cycle(results=left, reply0=1)
    assert (out["value0"], out["done_tag0"]) == (12, 11)
    out = cycle(tickets=right, offers=right, results=right, head_valid=1, head=12,
                accept1=1, reply1=1)
    assert (out["value1"], out["done_tag1"]) == (16, 12)

    # Local reset drains unit zero's command and leaves unit one intact.
    cycle(valid0=1, tag=13, a=1, b=2)
    cycle(tickets=left, offers=left, head_valid=1, head=13, valid1=1, tag=14, a=6, b=9)
    cycle(offers=left, reset0=1)
    cycle(offers=left, accept0=1)
    cycle(drains=(1, 0), reply0=1)
    out = cycle(tickets=right, offers=right, results=right, head_valid=1, head=14,
                accept1=1, reply1=1)
    assert (out["value1"], out["count0"], out["count1"]) == (17, 0, 1)
    cycle(valid_mem=1, tag=15, a=UART, device=1)
    out = cycle(tickets=mem, offers=mem, head_valid=1, head=15,
                valid1=1, tag=16, a=1, b=1)
    assert out["cmd_addr"] == UART and not out["cmd_write"]
    cycle(offers=mem, flush=1)
    cycle(offers=mem, cmd_ready=1, reply=1, value=0x51)
    assert cycle(results=mem)["result"] == 0x51
    out = cycle(head_valid=1, head=16, accept1=1)
    assert out["idle"] and not out["busy0"] and not out["busy1"]
    assert (out["count0"], out["count1"]) == (0, 2)
    sim.replay()


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--out", required=True)
    args = parser.parse_args()
    run(Simulation("tests/lsu/effects_test.syl", "TestEffects", args.out))
