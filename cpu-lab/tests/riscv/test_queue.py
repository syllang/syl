"""Exercise shared age selection, reservation, read timing and multiply latency."""
from argparse import ArgumentParser
from itertools import product
from pathlib import Path
import json
import tempfile
from test_faults import words
from test_v1 import check, emit, params, reference, simulate


def directed(folder, config):
    # x7 has an older incomplete writer and a younger independent writer.
    # x8 must read the younger value. Subsequent dependent multiplies stall
    # until delivery and use either bypass or sampled writeback.
    mul = lambda d, a, b: 0x02000033 | d << 7 | a << 15 | b << 20
    code = words(0x300093, 0x400113, mul(7, 1, 2), 0x1300393, 0x138413,
                 mul(7, 8, 2), mul(8, 7, 2), mul(9, 8, 2), 0x00848533,
                 mul(11, 8, 9), 0x2900613, 0x100073)
    expected = reference(code, config["X"])
    got, stats = simulate(folder, code, fast=True, log="directed.txt")
    assert got == expected, (config, got, expected)
    assert got[4][-1][8] == 20
    assert got[8][-1][10] == 1600
    if not config["DUAL"]:
        assert stats["pairs"] == 0
    # The previous ALU can retire while fetch is entering its interrupt
    # boundary. If so, offer another boundary before executing the store.
    image = bytes.fromhex("8540")+words(0x2023, 0x200113, 0x100073)
    skipped, _ = simulate(folder, image, turn=2, fast=True, log="interrupt.txt")
    assert [v[0] for v in skipped] == ["R", "R", "T"], skipped
    assert [v[1]-0x80000000 for v in skipped] == [0, 6, 10], skipped
    return stats


def main(out, seed, full):
    out.mkdir(exist_ok=True, parents=True)
    runs = []
    for i, (config, msg) in enumerate([
        (dict(QUEUE=True, RF=2), "RF must be zero or one"),
        (dict(QUEUE=True, LATENCY=2), "requires LATENCY"),
        (dict(QUEUE=True, F=True), "F requires direct"),
        (dict(QUEUE=False, RF=1), "require QUEUE"),
    ]):
        emit(out, dict(X=32, **config), reject=msg)
    for x, rf in product((32, 64), (0, 1)):
        duals = [False, True] if full else [True]
        for dual in duals:
            timing = {}
            for latency in ([1, 3, 6] if full else [1, 6]):
                for bypass in [False, True]:
                    cfg = dict(params(x, True, True, True, True, dual, True),
                               LATENCY=latency, BYPASS=bypass, RF=rf, QUEUE=True)
                    folder = out / f"case{len(runs)}"
                    run = check(folder, cfg, seed, verify_extension=full)
                    run["directed"] = directed(folder, cfg)
                    timing[latency, bypass] = run["directed"]["cycles"]
                    runs.append(run)
                    print(run, flush=True)
            assert timing[6, False] > timing[6, True], timing
            assert timing[6, True] > timing[1, True], timing
    (out/"results.json").write_text(json.dumps(dict(seed=seed, runs=runs), indent=2)+"\n")


if __name__ == "__main__":
    parser = ArgumentParser()
    parser.add_argument("--out", type=Path)
    parser.add_argument("--seed", type=int, default=20261230)
    parser.add_argument("--full", action="store_true")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as tmp:
        main((args.out or Path(tmp)).resolve(), args.seed, args.full)
