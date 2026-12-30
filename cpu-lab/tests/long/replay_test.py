"""External reproduction with the saved native source snapshot and compact input tape."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import struct
import subprocess
import sys

LAB = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(LAB / "tools" / "long"))
sys.path.insert(0, str(LAB / "tests"))
from native import rpc


def verify(folder):
    meta = json.loads((folder / "run.json").read_text())
    for name, expected in meta["sha256"].items():
        if hashlib.sha256((folder / name).read_bytes()).hexdigest() != expected:
            raise ValueError(f"replay input changed: {name}")
    root = folder.parent
    config = json.loads((root / "configuration.json").read_text())
    for files, base in ((config["sources"], root), (config["rtl"], root / "rtl")):
        for name, expected in files.items():
            if hashlib.sha256((base / name).read_bytes()).hexdigest() != expected:
                raise ValueError(f"stale build input: {name}")
    return meta


def oracle(folder, meta):
    # Independent Python decode on the RTL's checked, compact retirement ledger.
    from oracle import Machine
    words = (x for (x,) in struct.iter_unpack("<I", (folder / "image.bin").read_bytes()))
    isa = "la32r" if meta["profile"].startswith("ooo") else "rv32"
    machine = Machine(isa, words, fx=True)
    cycle = order = 0
    records = struct.iter_unpack("<HII", (folder / "retire.bin").read_bytes())
    for gap, tag, value in records:
        cycle += gap
        step = machine.step()
        expected_tag = order % 8 if meta["profile"] == "ooo-wrap" else order
        if (step["kind"] != "retire" or step["next_pc"] != 4*(order+1)
                or expected_tag != tag or (step["gpr"] and value != step["gpr"][1])):
            raise ValueError(dict(cycle=cycle, order=order, tag=tag, value=value, step=step))
        order += 1
    if order != meta["requested"]:
        raise ValueError(dict(unmatched=meta["requested"] - order))
    return dict(retired=order, last_cycle=cycle)


def drives(folder, top):
    ooo = top in ("P0", "P")
    image = (folder / "image.bin").read_bytes()
    n = len(image)//4
    pos = 0
    for cycle, flags in enumerate((folder / "inputs.bin").read_bytes()):
        d = dict(rst=int(cycle == 0), local_reset0=0, local_reset1=0)
        if ooo:
            d["advance"] = int(not (flags & 1))
            if top == "P":
                d.update(cmd_ready=1, rsp_valid=0, rsp_data=0, rsp_err=0)
        else:
            d.update(freeze=flags & 1, flush=0, wb_ready=int(not (flags & 2)))
            if top == "V11":
                d.update(cmd_ready=1, rsp_valid=0, rsp_data=0, rsp_err=0, rsp_id=0)
        for lane in range(2):
            pc = 4*(pos+lane)
            valid = cycle != 0 and pos+lane < n
            d[f"pc{lane}"] = pc
            d[f"insn{lane}"] = struct.unpack_from("<I", image, pc)[0] if valid else 0
            d[("valid" if ooo else "v") + str(lane)] = int(valid)
            d[f"cmd_ready{lane}"] = int(not flags & (4 << (2*lane)))
            d[f"respond{lane}"] = int(not flags & (8 << (2*lane)))
        yield {key: format(value, "b") for key, value in d.items()}
        pos += flags >> 6


def native_replay(folder, sylc):
    meta = verify(folder)
    root = folder.parent
    config = json.loads((root / "configuration.json").read_text())
    ooo = meta["profile"].startswith("ooo")
    src = root / "src"
    host = ("ooo/" if ooo else "inorder/") + config["top"].lower() + ".syl"
    cmd = [sylc, "sim", "--package-root", src, src / "cores" / host,
           "--top", config["top"], "--interactive"]
    for p in config["params"]:
        cmd.extend(["--param", p])
    first = json.loads((folder / "first.json").read_text())
    start = max(0, first["cycle"]-32)
    path = folder / "replay" / "ports.txt"
    lines = iter(path.read_text().splitlines())
    checks = 0
    with subprocess.Popen(cmd, text=True, stdin=subprocess.PIPE, stdout=subprocess.PIPE) as child:
        hello = json.loads(child.stdout.readline())
        if hello != json.loads((root / "native.json").read_text()):
            raise ValueError("native source, memory or port identity changed")
        inputs = [p["name"] for p in hello["ports"] if p["direction"] == "in" and not p["clock"]]
        outputs = [p["name"] for p in hello["ports"] if p["direction"] == "out"]
        try:
            for cycle, drive in enumerate(drives(folder, config["top"])):
                if cycle < start:
                    rpc(child, op="step", drive=drive, clocks=["clk"])
                    continue
                for post, op in enumerate((dict(drive=drive), dict(clocks=["clk"]))):
                    row = list(map(int, next(lines).split()))
                    if not post:
                        if [int(drive[k], 2) for k in inputs] != row[:len(inputs)]:
                            raise ValueError(f"input mismatch at cycle {cycle}")
                        row = row[len(inputs):]
                    values = rpc(child, op="step", read=outputs, **op)["values"]
                    if not cycle and not post:
                        continue
                    for key, expected in zip(outputs, row, strict=True):
                        if set(values[key])-set("01") or int(values[key], 2) != expected:
                            raise ValueError(dict(cycle=cycle, post=post, signal=key,
                                                  native=values[key], rtl=expected))
                        checks += 1
        finally:
            rpc(child, op="close")
    if child.returncode or next(lines, None) is not None or not checks:
        raise ValueError("incomplete native replay")
    return dict(start=start, checks=checks, first=first)


if __name__ == "__main__":
    p = argparse.ArgumentParser()
    p.add_argument("folder", type=Path)
    p.add_argument("--sylc", default=os.environ.get("SYLC", "sylc"))
    args = p.parse_args()
    folder = args.folder.resolve()
    meta = verify(folder)
    if (folder / "first.json").exists():
        print(json.dumps(native_replay(folder, args.sylc)))
    else:
        print(json.dumps(oracle(folder, meta)))
