"""Exercise candidate A against the Q models. Persist stimulus and both waves."""
import argparse
import hashlib
import json
from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parent))
from replay_test import LAB, Native, stage

sys.path[:0] = [str(LAB), str(LAB / "tests")]
import events
from oracle import Dma, Machine, Violation, frames

PROFILES = {
    "V0": [dict(LATENCY=1), dict(LATENCY=3), dict(LATENCY=3, RF=1, ADD1=False),
           dict(LATENCY=3, ADD0=False, ADD1=True)],
    "P0": [dict(LATENCY=1), dict(LATENCY=3), dict(LATENCY=3, RF=1, ADD1=False),
           dict(LATENCY=3, ADD0=False, ADD1=True)],
    "DmaTop": [dict(N=2, RR=True, L=1), dict(N=3, RR=False, L=3)],
}


def program(rv):
    # The two ADD4s wrap byte zero, whereas a scalar add would carry.
    if rv:
        words = [0x0ff00093, 0x00400113, 0x022081b3, 0x00118233]
        ops = [0xb, 0xb, 0x100b, 0x200b, 0x0200200b, 0x200b]
        for rd, op in enumerate(ops, 5):
            words.append(op | 2 << 20 | 1 << 15 | rd << 7)
    else:
        words = [0x0283fc01, 0x02801002, 0x001c0823, 0x00100464]
        ops = [0xfc000000, 0xfc000000, 0xfc008000, 0xfc010000, 0xfc018000, 0xfc010000]
        for rd, op in enumerate(ops, 5):
            words.append(op | 2 << 10 | 1 << 5 | rd)
    return words


def header(top, params, image):
    digest = hashlib.sha256(json.dumps(image, sort_keys=True).encode()).hexdigest()
    return events.header(design=f"A/{top}", image=digest, seed=0, model="Q",
                         config=params, tool="sylc")


def cpu(sim, params):
    rv = sim.top == "V0"
    words = program(rv)
    meta = header(sim.top, params, words)
    isa = Machine("rv32" if rv else "la32r", words, fx=True)
    rows = []
    accepted = retired = 0
    mul = {}
    completed = []
    raw_cycles, bypass_cycles, conflicts = [], [], []
    issues, wakes, pairs = [], [], []
    for cycle in range(200):
        pins = dict(rst=int(cycle == 0), cmd_ready0=int(cycle % 4 == 1), cmd_ready1=1,
                    respond0=int(cycle % 5 == 1), respond1=1)
        for i in range(2):
            n = accepted + i
            valid = bool(cycle and n < len(words))
            pins[("v" if rv else "valid") + str(i)] = int(valid)
            pins[f"pc{i}"] = n * 4
            pins[f"insn{i}"] = words[n] if valid else 0
        # Hold the divider mid-iteration. Neither stall should touch the multiply.
        if rv:
            pins.update(wb_ready=int(cycle % 5 != 2), freeze=int(25 <= cycle < 30))
        else:
            pins["advance"] = int(not 25 <= cycle < 30)
        y = sim.tick(**pins)
        debug, arch = [], []
        if cycle:
            for i in range(2):
                fire = y[f"take{i}"] if rv else y[f"ready{i}"] and pins[f"valid{i}"]
                if fire:
                    accepted += 1
                    tag = y[("tag" if rv else "token") + str(i)]
                    debug.append(events.debug(i, str(tag), "accept"))
            if rv:
                if y["raw"]:
                    raw_cycles.append(cycle)
                if y["bypassed"]:
                    bypass_cycles.append(cycle)
                if y["conflict"]:
                    conflicts.append(cycle)
            else:
                if y["issue"]:
                    issues.append([cycle, y["issue_tag"]])
                if y["wb"]:
                    assert y["wake"], (cycle, "missing wake", y)
                    wakes.append([cycle, y["wb_tag"]])
                    debug.append(events.debug(0, str(y["wb_tag"]), "wake"))
                if y["commit1"]:
                    assert y["commit0"]
                    pairs.append(cycle)
            issued_mul = y["mul_issue"] if rv else y["issue"] and y["issue_mul"]
            if issued_mul:
                token = y["tag0" if rv else "issue_tag"]
                mul[token] = cycle
                debug.append(events.debug(0, str(token), "execute"))
            if y["mul_done" if rv else "wb"]:
                token = y["mul_tag" if rv else "wb_tag"]
                if token in mul:
                    completed.append(cycle - mul.pop(token))
                    assert completed[-1] == params["LATENCY"], (cycle, "early result", token)
            for token, start in mul.items():
                assert cycle - start < params["LATENCY"], (cycle, "missing result", token)
            for i in range(1 if rv else 2):
                if y["retire" if rv else f"commit{i}"]:
                    rd = y["rd" if rv else f"rd{i}"]
                    pc = y["pc" if rv else f"retire_pc{i}"]
                    insn = y["insn" if rv else f"retire_insn{i}"]
                    dest = y["data" if rv else f"data{i}"]
                    token = str(y["token" if rv else f"tag{i}"])
                    npc = pc + 4 if rv else y[f"next_pc{i}"]
                    assert not rv or not y["trap"], (cycle, y)
                    arch.append(events.commit(0, retired, token, pc, insn, npc,
                                              gpr=[rd, dest] if rd else None))
                    retired += 1
        rows.append(events.frame(cycle, inputs=pins, debug=debug, arch=arch))
        if retired == len(words) and not arch:
            break
    assert accepted == retired == len(words), (accepted, retired)
    assert completed == [params["LATENCY"]] and not mul, (completed, mul)
    expected = sim.folder / "expected.jsonl"
    actual = sim.folder / "native.jsonl"
    events.write(expected, meta, frames(isa, len(words)))
    events.write(actual, meta, rows)
    verdict = events.compare(expected, actual, prefix=sim.folder / "first")
    assert verdict["ok"], verdict
    stats = dict(cycles=len(rows), retired=retired, mul=completed)
    if rv:
        assert raw_cycles and bypass_cycles and conflicts, stats
        stats.update(raw=raw_cycles, bypass=bypass_cycles, conflict=conflicts)
    else:
        assert len(issues) == len(wakes) == len(words)
        if params["LATENCY"] == 3 and not params.get("RF"):
            order = [tag for _, tag in issues]
            assert pairs and order.index(4) < order.index(3), (issues, pairs)
        stats.update(issue=issues, wake=wakes, dual_commit=pairs)
    return stats


def dma(sim, params):
    n = params["N"]
    memory = {addr: (addr * 13 + 51) & 255 for addr in range(n * 64)}
    oracle = Dma(memory, n, params["L"])
    pending = []
    rows = []
    launches = done = writes = 0
    for cycle in range(250):
        offer = pending[0] if pending else (0, 0)
        pins = dict(rst=int(cycle == 0), start=int(0 < cycle and launches < n),
                    channel=launches, src=64 * launches, dst=1024 + 64 * launches,
                    words=4, req_ready=int(cycle % 4 != 2), rsp_valid=int(bool(pending)),
                    rsp_id=offer[0], rsp_data=offer[1])
        y = sim.tick(**pins)
        debug = []
        if cycle:
            if pins["start"] and y["ready"]:
                oracle.start(cycle, launches, pins["src"], pins["dst"], 4)
                launches += 1
            if pending and y["rsp_ready"]:
                oracle.response(cycle, *pending.pop(0))
            if y["req_valid"] and pins["req_ready"]:
                k, addr = y["req_id"], y["req_addr"]
                oracle.request(cycle, k, y["req_write"], addr, y["req_data"])
                debug.append(events.debug(k, str(cycle), "memory", transaction=str(addr)))
                data = 0
                if not y["req_write"]:
                    data = sum(memory[addr + j] << (8*j) for j in range(4))
                else:
                    writes += 1
                pending.append((k, data))
            for k in range(n):
                if y["done"] & (1 << k):
                    oracle.done(cycle, k)
                    done += 1
        rows.append(events.frame(cycle, inputs=pins, debug=debug))
        if done == n and not y["busy"]:
            break
    oracle.finish()
    assert not pending and done == launches == n and writes == n * 4
    events.write(sim.folder / "native.jsonl", header(sim.top, params, memory), rows)
    return dict(cycles=len(rows), done=done, writes=writes)


def fault_test(folder, top, params):
    # Inject a real wiring error in the isolated package. Demand the
    # corresponding independent model failure and preserve the exact prefix.
    fault = {
        "V0": ("sum0 := add4(lhs, rhs)", "sum0 := lhs + rhs"),
        "P0": ("add4_en => add4(lhs, rhs)", "add4_en => lhs + rhs"),
        "DmaTop": ("dst: dst,", "dst: dst + 4,"),
    }[top]
    cmd = stage(folder, top, params, fault=fault)
    with Native(folder, top, cmd) as sim:
        try:
            (dma if top == "DmaTop" else cpu)(sim, params)
        except Violation as exc:
            assert top == "DmaTop" and exc.code == "address", exc
            report = dict(code=exc.code, details=exc.args[1:])
        except AssertionError as exc:
            report = exc.args[0]
            assert top != "DmaTop" and report["code"] == "DIFF", report
            assert report["field"] == "gpr" and report["observed"]["pc"] == 16, report
            assert events.replay(folder / "first")["ok"]
        else:
            raise AssertionError(f"missed {top} fault")
    (folder / "fault.json").write_text(json.dumps(report, indent=2))
    print(top, "detected", report["code"], flush=True)


def timing_fault(folder, top, delta):
    # Keep the declared latency at three. Change only the actual depth
    # inside a private copy of the shared multiplier.
    fault = ("place MulLoDelay<WIDTH, LATENCY>", f"place MulLoDelay<WIDTH, {3 + delta}>",
             "packages/mul/killable_mul_lo.syl")
    params = dict(LATENCY=3)
    cmd = stage(folder, top, params, fault=fault)
    with Native(folder, top, cmd) as sim:
        try:
            cpu(sim, params)
        except AssertionError as exc:
            cycle, code, token = exc.args[0]
            issue_pin = "mul_issue" if top == "V0" else "issue_mul"
            issue, = [i for i, edge in enumerate(sim.steps[::2])
                      if edge["expect"].get(issue_pin) == "1"]
            assert cycle == issue + (2 if delta < 0 else 3), (issue, cycle)
            assert code == ("early result" if delta < 0 else "missing result")
            report = dict(code=code, cycle=cycle, issue=issue, token=token, delta=delta)
        else:
            raise AssertionError(f"missed {top} timing fault {delta}")
    (folder / "fault.json").write_text(json.dumps(report, indent=2))
    print(top, "detected", report, flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--top", choices=PROFILES)
    parser.add_argument("--faults", action="store_true")
    args = parser.parse_args()
    if not __debug__:
        raise RuntimeError("Checks require Python assertions")
    for top, configs in PROFILES.items():
        if args.top and args.top != top:
            continue
        for index, params in enumerate(configs):
            folder = args.out.resolve() / f"{top}-{index}"
            cmd = stage(folder, top, params)
            with Native(folder, top, cmd) as sim:
                result = (dma if top == "DmaTop" else cpu)(sim, params)
            sim.replay()
            summary = dict(top=top, params=params, **result)
            (folder / "summary.json").write_text(json.dumps(summary, indent=2))
            print(summary, flush=True)
        if args.faults:
            fault_test(args.out.resolve() / f"{top}-fault", top, configs[0])
            if top != "DmaTop":
                timing_fault(args.out.resolve() / f"{top}-early", top, -1)
                timing_fault(args.out.resolve() / f"{top}-late", top, 1)


if __name__ == "__main__":
    main()
