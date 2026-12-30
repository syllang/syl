"""Translate a crosscheck pin capture to the shared events schema, then replay a fault."""
import argparse
import hashlib
import json
from pathlib import Path
import struct
import sys

sys.path.insert(0, str(Path(__file__).resolve().parent))
from replay_test import LAB, verify


def load_rows(folder, ooo):
    hello = json.loads((folder.parent / "native.json").read_text())
    inputs = [p["name"] for p in hello["ports"] if p["direction"] == "in" and not p["clock"]]
    outputs = [p["name"] for p in hello["ports"] if p["direction"] == "out"]
    lines = (folder / "ports.txt").read_text().splitlines()
    order = accepted = 0
    live = {}
    for cycle, (pre, post) in enumerate(zip(lines[::2], lines[1::2], strict=True)):
        sample = dict(zip(inputs+outputs, map(int, pre.split()), strict=True))
        state = dict(zip(outputs, map(int, post.split()), strict=True))
        drive = {k: sample[k] for k in inputs}
        debug, arch = [], []
        if not sample["rst"]:
            for n in range(2):
                transfer = (sample[f"valid{n}"] and sample[f"ready{n}"] if ooo
                            else sample[f"take{n}"])
                if transfer:
                    tag = sample[f"token{n}" if ooo else f"tag{n}"]
                    if tag in live:
                        raise ValueError(f"duplicate live token {tag}")
                    live[tag] = f"h0-{accepted}"
                    accepted += 1
                    debug.append(events.debug(n, live[tag], "accept"))
            if ooo and sample["issue"]:
                debug.append(events.debug(0, live[sample["issue_tag"]], "execute"))
            for n in range(2 if ooo else 1):
                if not sample[f"commit{n}" if ooo else "retire"]:
                    continue
                tag = sample[f"tag{n}" if ooo else "token"]
                pc = sample[f"retire_pc{n}" if ooo else "pc"]
                insn = sample[f"retire_insn{n}" if ooo else "insn"]
                next_pc = sample[f"next_pc{n}"] if ooo else sample.get("next_pc", pc + 4)
                rd = sample[f"rd{n}" if ooo else "rd"]
                data = sample[f"data{n}" if ooo else "data"]
                token = live.pop(tag)
                debug.append(events.debug(n, token, "commit"))
                arch.append(events.commit(0, order, token, pc, insn, next_pc,
                                          gpr=[rd, data] if rd else None))
                order += 1
        yield events.frame(cycle, inputs=drive, state=state, debug=debug, arch=arch)


def source(root, top, name):
    src = json.loads((root / "map.json").read_text())
    module = next(m for m in src["modules"] if m["name"] == top)
    symbol = next(s for s in module["symbols"] if s["name"] == name and s["direction"])
    rtl = root / "rtl" / Path(module["file"]).name
    if hashlib.sha256(rtl.read_bytes()).hexdigest() != module["sha256"]:
        raise ValueError("stale source map")
    return {key: symbol[key] for key in ("name", "source", "generated")}


def run(root, output):
    from oracle import Machine, frames

    output.mkdir(parents=True)
    folder = root / "cross"
    meta = verify(folder)
    config = json.loads((root / "configuration.json").read_text())
    ooo = meta["profile"].startswith("ooo")
    isa = "la32r" if ooo else "rv32"
    words = [x for x, in struct.iter_unpack("<I", (folder / "image.bin").read_bytes())]
    machine = Machine(isa, words, fx=True)
    shared = dict(image=meta["sha256"]["image.bin"], seed=meta["seed"],
                  config=dict(isa=isa, profile=meta["profile"]))
    ref, actual = output / "reference.jsonl", output / "rtl.jsonl"
    header = events.header(**shared, design=isa, model="Machine", tool="python")
    events.write(ref, header, frames(machine, len(words)))
    rows = list(load_rows(folder, ooo))
    header = events.header(**shared, design=config["top"], model="rtl", tool=config["verilator"])
    events.write(actual, header, rows)
    result = events.compare(ref, actual)
    if not result["ok"]:
        raise RuntimeError(result)
    # Corrupt just the observer. Retain the original capture and post-edge state.
    target = next(row for row in rows if any(c["order"] == 2 for c in row["arch"]))
    lane = next(i for i, c in enumerate(target["arch"]) if c["order"] == 2)
    selected = target["arch"][lane]
    selected["gpr"][1] ^= 1
    bad, prefix = output / "corrupt.jsonl", output / "prefix"
    events.write(bad, header, rows)
    diff = events.compare(ref, bad, prefix=prefix)
    if diff["code"] != "DIFF" or diff["field"] != "gpr" or not events.replay(prefix)["ok"]:
        raise RuntimeError(diff)
    port = f"data{lane}" if ooo else "data"
    report = dict(check=result, negative=diff, cycle=target["cycle"], order=selected["order"],
                  token=selected["token"], lane=lane, port=source(root, config["top"], port))
    (output / "report.json").write_text(json.dumps(report, indent=2))
    print(meta["profile"], result, diff["code"], selected["token"], port)


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("root", type=Path)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--lab", type=Path, default=LAB)
    args = parser.parse_args()
    sys.path[:0] = [str(args.lab), str(args.lab / "tests")]
    import events
    run(args.root.resolve(), args.out)
