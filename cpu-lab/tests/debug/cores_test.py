"""Inject a multiplier defect before compilation in an isolated copy of both CPUs."""

import argparse
import json
import os
from pathlib import Path
import shutil
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parent))
from debug_test import LAB, LSP, Simulation, cli, events, failure

sys.path.insert(0, str(LAB / "tests"))
from oracle import Machine, frames

CASES = {
    "v0": ("rv32", [0x00300093, 0x00400113, 0x022081b3], "V0Units_0"),
    "p0": ("la32r", [0x02800c01, 0x02801002, 0x001c0823], "P0Execute_0"),
}


def run_sim(sim, words, rv):
    admitted = retired = 0
    sim.cycle(rst=1)
    valid = "v" if rv else "valid"
    for cycle in range(100):
        drive = dict(cmd_ready0=1, cmd_ready1=1, respond0=1, respond1=1)
        drive["wb_ready" if rv else "advance"] = 1
        for lane in range(2):
            i = admitted + lane
            if i < len(words):
                drive.update({f"{valid}{lane}": 1, f"pc{lane}": 4*i, f"insn{lane}": words[i]})
        out = sim.cycle(**drive)
        debug = []
        arch = []
        for lane in range(2):
            if drive.get(f"{valid}{lane}") and out[("take" if rv else "ready") + str(lane)]:
                tag = out[("tag" if rv else "token") + str(lane)]
                debug.append(events.debug(lane, f"0:{tag}", "accept"))
                admitted += 1
        if out["mul_issue" if rv else "issue_mul"]:
            tag = out["tag0" if rv else "issue_tag"]
            debug.append(events.debug(0, f"0:{tag}", "execute", reason="mul issue grant"))
        if out["mul_done" if rv else "wb"]:
            tag = out["mul_tag" if rv else "wb_tag"]
            debug.append(events.debug(0, f"0:{tag}", "writeback"))
        for lane in ([""] if rv else ["0", "1"]):
            if not out["retire" if rv else "commit" + lane]:
                continue
            tag = out["token" if rv else "tag" + lane]
            token = f"0:{tag}"
            pc = out["pc" if rv else "retire_pc" + lane]
            insn = out["insn" if rv else "retire_insn" + lane]
            rd = out["rd" + lane]
            debug.append(events.debug(int(lane or 0), token, "commit"))
            arch.append(events.commit(0, retired, token, pc, insn,
                                      out.get("next_pc", pc + 4) if rv else out["next_pc" + lane],
                                      gpr=[rd, out["data" + lane]] if rd else None))
            retired += 1
        yield events.frame(cycle, inputs=drive, arch=arch, debug=debug)
        if retired == len(words):
            return
    raise AssertionError("timeout")


def run_core(temp, name, products):
    isa, words, owner = CASES[name]
    if products and name == "v0":
        owner = "V11Units_0.units"
    design = {"p0": "p", "v0": "v11"}[name] if products else name
    root = temp / name
    out = temp / (name + "-debug")
    binding = temp / (name + ".json")
    host = "cores/inorder" if isa == "rv32" else "cores/ooo"
    source = root / host / (design + ".syl")
    reservation = "prefix.syl" if isa == "rv32" else "base.syl"
    files = ["extensions/fx.syl", "packages/mul/killable_mul_lo.syl",
             f"{host}/{design}.syl", f"{host}/{reservation}"]
    bindings = [name]
    if products:
        files.append("cores/lsu/lsu.syl")
        if isa == "rv32":
            files.extend(["packages/storage/rf.syl", f"{host}/hazard.syl",
                          f"{host}/reserved.syl", f"{host}/v0.syl"])
            bindings.append("v11")
        else:
            bindings.append("extra")
    # Match the editor's source set to the compiler's import closure.
    for file in files:
        (root / file).parent.mkdir(parents=True, exist_ok=True)
        shutil.copy(temp / file, root / file)
    (root / "bindings").mkdir()
    for unit in bindings:
        shutil.copy(temp / f"profiles/c/bindings/{unit}.syl", root / "bindings")
    signal = owner + ".multiply.rsp_value"
    probe = dict(slot=0, stage="execute", install="multiply", signal=signal)
    binding.write_text(json.dumps(dict(package="mul@1", probes=[probe])))
    top = design.upper()
    options = ["--root", root, "--source", source, "--bindings", binding, "--out", out]
    wrong = temp / (name + "-wrong.json")
    for package, altered, error in (
        ("mul@1", dict(probe, install="divide"), "wrong native placement"),
        ("mul@1", dict(probe, install="divide", reason="fixed"), "manual reason"),
        ("unrelated@1", probe, "wrong native package"),
    ):
        wrong.write_text(json.dumps(dict(package=package, probes=[altered])))
        cli("capture", "--top", top, "--root", root, "--source", source, "--bindings", wrong,
            "--out", temp / (name + "-" + error), error=error)
    saved = cli("capture", "--top", top, *options)
    sim = Simulation(root, source, out)
    try:
        actual = list(run_sim(sim, words, isa == "rv32"))
    finally:
        sim.close()
    reference = frames(Machine(isa, words), len(words))
    prefix = failure(temp / (name + "-failure"), saved, reference, actual)
    result = cli("explain", *options, *prefix, "--lsp", LSP)
    hit, = result["hits"]
    diff = result["failure"]
    assert diff["field"] == "gpr" and diff["observed"]["order"] == 2
    assert diff["observed"]["token"] == hit["event"]["token"]
    assert [e["stage"] for e in result["timeline"]] == ["accept", "execute", "writeback", "commit"]
    assert hit["implementation"].endswith(".KillableMulLo")
    services = hit["binding"]["services"]
    assert {edge["dst"] for edge in services} == {"multiply.req_lhs", "multiply.req_rhs"}
    assert all(edge["capacity"] == 2 and edge["priority"] == 0 for edge in services)
    assert hit["key"]["package"] == "mul@1"
    print("PASS", design, diff["field"], diff["observed"]["gpr"], hit["event"],
          hit["signal"], hit["rtl"]["range"])
    source = root / "bindings" / (name + ".syl")
    source.write_text(source.read_text().replace("multiply", "renamed"))
    cli("explain", *options, *prefix, error="instance mismatch")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--products", action="store_true", help="exercise V11 and P")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as tmp:
        temp = Path(tmp).resolve()
        src = Path(os.environ.get("CPU_LAB", LAB))
        paths = ["profiles/c", "cores/inorder", "cores/ooo", "extensions", "packages/mul"]
        if args.products:
            paths.extend(["cores/lsu", "packages/storage"])
        for path in paths:
            shutil.copytree(src / path, temp / path, copy_function=shutil.copyfile)
        os.environ["CPU_LAB"] = str(temp)
        multiplier = temp / "packages/mul/killable_mul_lo.syl"
        text = multiplier.read_text()
        assert text.count("req_lhs * req_rhs") == 1
        multiplier.write_text(text.replace("req_lhs * req_rhs", "req_lhs + req_rhs"))
        for name in CASES:
            run_core(temp, name, args.products)


if __name__ == "__main__":
    main()
