"""Check that the installed DMA binding determines the board's write data."""

import argparse
import hashlib
import json
from pathlib import Path
import re
import sys

sys.path.insert(0, str(Path(__file__).resolve().parent))
from engine_test import Native, TO_BOARD, sample, sources


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def replay(args, root, rows, mutate):
    flags = sources(args.lab.resolve(), root, "v11", True)["BoardIo"]
    dest = args.out / ("injected" if mutate else "baseline")
    dest.mkdir()
    board = Native("BoardIo", flags, dest)
    try:
        for cycle, (pins, pre, post) in enumerate(rows):
            # Idle command payloads were not recorded. BusClient samples
            # these only on a valid command. Both controls are mandatory.
            signals = pins | {key: pre.get(key, 0) for key in TO_BOARD}
            if pre["cmd_valid"]:
                signals.update({key: pre[key] for key in TO_BOARD})
            signals["rsp_ready"] = pre["rsp_ready"]
            actual = board.step(signals)
            expected = {k: v for k, v in pre.items() if k in board.outputs}
            hit = mutate and pre["dma_req"] and pre["dma_write"]
            if hit:
                expected["dma_data"] ^= 1
            observed = sample(actual, expected)
            if observed != expected:
                raise AssertionError(f"cycle {cycle} expected {expected}, got {observed}")
            if hit:
                return dict(cycle=cycle, channel=pre["dma_id"], address=pre["dma_addr"],
                            expected=pre["dma_data"], observed=observed["dma_data"],
                            source=board.digest)
            expected = {k: v for k, v in post.items() if k in board.outputs}
            if sample(board.step(signals, True), expected) != expected:
                raise AssertionError(f"cycle {cycle} incorrect post-edge board outputs")
        if mutate:
            raise AssertionError("missing DMA write")
        return board.digest
    finally:
        board.close()


def run(args):
    args.out.mkdir(parents=True)
    original = args.bindings.resolve() / "bindings/d.syl"
    result = json.loads((args.source / "result.json").read_text())
    rows = [json.loads(line) for line in (args.source / "pins.jsonl").read_text().splitlines()]
    if len(rows) != result["cycles"] or digest(original) != result["dma_binding_sha256"]:
        raise ValueError("incomplete transcript or stale DMA binding")
    source = replay(args, args.bindings.resolve(), rows, False)
    if source != result["io"]:
        raise ValueError("board build differs from the captured system")

    # Preserve the delivered top's signature and its selected provider.
    # Change only the internal response data connection in a private file.
    changed, sites = re.subn(r"\brsp_data:\s*rsp_data\s*,",
                             "rsp_data: rsp_data xor UInt<32>(1),", original.read_text())
    if sites != 1:
        raise ValueError(f"expected one response connection in {original}, found {sites}")
    private = args.out.resolve() / "probe"
    (private / "bindings").mkdir(parents=True)
    (private / "bindings/d.syl").write_text(changed)
    evidence = replay(args, private, rows, True)
    if source == evidence["source"] or digest(original) != result["dma_binding_sha256"]:
        raise AssertionError("expected a distinct isolated build and unchanged installed binding")
    evidence.update(baseline=source, binding=result["dma_binding_sha256"])
    (args.out / "detected.json").write_text(json.dumps(evidence, indent=2))
    print(json.dumps(evidence))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source", type=Path)
    parser.add_argument("--lab", type=Path, required=True)
    parser.add_argument("--bindings", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    run(parser.parse_args())
