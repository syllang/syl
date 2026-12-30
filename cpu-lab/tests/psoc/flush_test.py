"""Replay the supervisor's clear loop followed by a continuous store loop.
Keep reference failures visible and reject any lost prefix on the Syl CPU.
"""
import argparse
from hashlib import sha256
import json
from pathlib import Path
import re
import shutil
import sys

sys.path.insert(0, str(Path(__file__).resolve().parent))
from run_test import HERE, MODEL, candidate, run
from oracle_test import DIGEST, words


def image(n):
    # lu12i.w r12,0x807f0; addi.w r13,r12,4*n; beq r12,r13,+16
    # st.w r0,r12,0; addi.w r12,r12,4; b -12; st.w r0,r12,0; b -4
    return words(0x1500FE0C, 0x0280018D + (n << 12), 0x5800118D, 0x29800180,
                 0x0280118C, 0x53FFF7FF, 0x29800180, 0x53FFFFFF)


def compile_one(out, soc, queues):
    out.mkdir()
    if soc:
        core = soc / "CoreNSCSCC.v"
        for name in re.findall(r'\$readmemb\("([^"]+)"', core.read_text()):
            if not re.fullmatch(r"CoreNSCSCC\.v_\w+\.bin", name):
                raise ValueError(name)
            shutil.copyfile(soc / name, out / name)
        files = ["-DREFERENCE", core]
    else:
        candidate(out, True, 15625, queues)
        core = out / "core.sv"
        files = [core, out / "peripherals.sv"]
    run(out, "iverilog", "-g2012", "-DSYNTHESIS", "-s", "flush_test", "-o", "sim",
        *files, MODEL, HERE / "flush_test.sv", log="compile.log")
    return sha256(core.read_bytes()).hexdigest()


def replay(out, code, limit, name, n):
    (out / "image.hex").write_text("".join(
        f"{int.from_bytes(code[i:i+4], 'little'):08x}\n" for i in range(0, len(code), 4)))
    run(out, "vvp", "sim", f"+words={len(code)//4}", f"+cycles={limit}", log=name+".log")
    lines = (out / (name+".log")).read_text().splitlines()
    trace = [line.split() for line in lines if line.startswith(("COMMIT ", "STORE ", "FINAL "))]
    commits = [(int(c), pc) for op, c, pc, *_ in trace if op == "COMMIT"]
    stores = [(int(x[1]), x[2], x[3]) for x in trace if x[0] == "STORE"]
    final = {addr: value for op, addr, value, *_ in trace if op == "FINAL"}
    report = dict(last_commit=commits[-1], last_write=stores[-1], commits=len(commits))
    if n:
        clear = [c for c, pc in commits if pc == "8000000c"]
        want = [f"{0x807f0000+i*4:08x}" for i in range(n+1)]
        first = {addr: next((c for c, a, _ in stores if a == addr), None) for addr in want}
        report.update(clear_commits=clear, first_write=first, final=[final[a] for a in want])
        if len(clear) != n:
            raise ValueError("unexpected loop count")
        if out.name.startswith("syl"):
            if commits[-1][0] < limit-64:
                raise ValueError("no forward progress")
            if any(v != "00000000" or a not in want for _, a, v in stores):
                raise ValueError("unexpected store")
            if any(v != ("00000000" if a in want else "a5a5a5a5") for a, v in final.items()):
                raise ValueError("wrong final SRAM contents")
            for addr, commit in zip(want, clear + [next(c for c, pc in commits if pc == "80000018")]):
                if first[addr] is None or first[addr] < commit:
                    raise ValueError("store lost or visible before retirement")
    return report


def main():
    p = argparse.ArgumentParser()
    p.add_argument("--limi", required=True, type=Path)
    p.add_argument("--scala-soc", required=True, type=Path)
    p.add_argument("--out", required=True, type=Path)
    args = p.parse_args()
    kernel = (args.limi / "supervisor_la/kernel/kernel.bin").read_bytes()
    if sha256(kernel).hexdigest() != DIGEST:
        raise ValueError("kernel hash")
    root = args.out.resolve()
    root.mkdir(parents=True)
    for n in (4, 5, 35):
        (root / f"n{n}.bin").write_bytes(image(n))
    summary = {}
    for name, soc, queues in [("rtl", args.limi.resolve() / "soc", "8/8"),
                              ("scala", args.scala_soc.resolve(), "32/16"),
                              ("syl8", None, "8/8"), ("syl32", None, "32/16")]:
        out = root / name
        row = dict(sha256=compile_one(out, soc, queues), queues=queues)
        if soc:
            row["boot"] = replay(out, kernel, 3000, "boot", None)
        for n in (4, 5, 35):
            row[f"n{n}"] = replay(out, image(n), 1400, f"n{n}", n)
        summary[name] = row
        print(name, row, flush=True)
    (root / "results.json").write_text(json.dumps(summary, indent=2)+"\n")


if __name__ == "__main__":
    main()
