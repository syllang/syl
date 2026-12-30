"""Install real C products, then compare CFU bus transfers to architectural state."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import sys


# Device number, blocked command edges, response latency. The last two
# commands run after a reset of device 0 only.
PROGRAM = [(0, 3, 5), (1, 1, 0), (0, 0, 3), (1, 4, 2), (0, 1, 1), (1, 2, 4)]
MUTANTS = {
    "repeat": ("not (abort or sent)", "not abort"),
    "premature": ("send => counter + 1", "offer => counter + 1"),
}


def install(lab, profile, out, *extra, reject=None):
    args = [sys.executable, "-IB", lab / "profiles/c/install.py", "--lab", lab,
            "--profile", profile, "--out", out, *extra]
    proc = subprocess.run(args, capture_output=True, text=True)
    if reject:
        out.with_suffix(".log").write_text(proc.stderr)
        assert proc.returncode and reject in proc.stderr, proc.stderr
        return
    if proc.returncode:
        raise RuntimeError(proc.stderr)
    print(profile, out.name, flush=True)
    return json.loads((out / "assembly.json").read_text())


def reservations(lab, root, host):
    root.mkdir()
    text = (lab / "profiles/c/bindings/v0.syl").read_text()
    if host == "V11":
        for name, opcode, widths in (("branch", 0x63, [0, 1]), ("store", 0x23, [0, 1, 2]),
                                     ("load", 3, [0, 1, 2, 4, 5])):
            for width in widths:
                code = opcode | width << 12
                for lane in (0, 1):
                    target = root / f"{name}-{width}-lane{lane}"
                    source = target.with_suffix(".syl")
                    source.write_text(remap(text, lane, code))
                    install(lab, host, target, "--binding", source, reject="overlap")
                    error = target.with_suffix(".log").read_text()
                    assert f"v11_{name}" in error and "custom_add" in error
                    assert str(source) in error and "reserved.syl" in error
    for name, encoding in (("add4", "0xb"), ("freeze", "0x100b"),
                           ("cfu0", "0x200b"), ("cfu1", "0x0200200b")):
        source = root / f"{name}.syl"
        source.write_text(text.replace("0x02000033", encoding))
        install(lab, host, root / name, "--binding", source, reject="overlap")
    if host == "V11":
        install(lab, host, root / "missing", "--param", "REQUIRE_ADD4=true",
                "--param", "ADD0=false", "--param", "ADD1=false", reject="no enabled lane")
    # Leave the unimplemented unsigned word load available.
    source = root / "outside.syl"
    source.write_text(text.replace("0x02000033", "0x6003"))
    install(lab, host, root / "outside", "--binding", source)


def remap(text, lane, opcode):
    old = f"is_add4(insn{lane})"
    assert text.count(old) == 1
    return (text.replace(old, f"custom_add(insn{lane})") +
            f"\nmap custom_add(w: UInt<32>) -> Bit = (w and 0xfe00707f) eq {opcode:#x}\n")


def reroute(lab, root, host):
    source = root / "custom.syl"
    text = (lab / "profiles/c/bindings/v0.syl").read_text()
    # Reuse V11's LW encoding on V0. The V11 test above rejects the
    # exact same downstream map on both lanes.
    opcode = 0x2003 if host == "V0" else 0x2b
    source.write_text(remap(text, 1, opcode))
    flags = ["--binding", source, "--param", "ADD0=false"]
    folder = root / "custom"
    record = install(lab, host, folder, *flags)
    # 255 and 1 produce zero with byte-wise addition but 256 with normal ADD.
    # Issue the custom word at the head alongside a competing younger word.
    # Finish with the same operands on the original, now uninstalled opcode.
    words = [0x0ff00093, 0x00100113, 0x00208180 | opcode, 0x00700213, 0x0020828b]

    def stimulus():
        yield {"rst": 1}
        index = 0
        for _ in range(24):
            pins = {"wb_ready": 1}
            if index < len(words):
                pins.update(v0=1, pc0=4 * index, insn0=words[index])
                if index == 2:
                    pins.update(v1=1, pc1=12, insn1=words[3])
            row = yield pins
            index += row["pre"]["take0"]

    for rows in execute(folder, record, stimulus()):
        events = [row["pre"] for row in rows[1:] if row["pre"]["retire"]]
        assert [e["insn"] for e in events] == words
        assert [e["pc"] for e in events] == [0, 4, 8, 12, 16]
        assert [e["trap"] for e in events] == [0, 0, 0, 0, 1]
        assert [e["data"] for e in events[:-1]] == [255, 1, 0, 7]
        assert not any(row["pre"]["take1"] for row in rows[1:])
    install(lab, host, root / "custom-replay", *flags, "--verify", folder / "assembly.json")
    install(lab, host, root / "changed", "--verify", folder / "assembly.json",
            reject="stale assembly instance")


def word(rv, device, rd):
    return (0x200b | device << 25 | rd << 7) if rv else (0xfc010000 | device << 15 | rd)


def drive(rv, program, removed=False):
    yield {"rst": 1}
    run = {"wb_ready": 1} if rv else {"advance": 1}
    if removed and not rv:
        # P has a legal-instruction admission port. Keep the invalid word
        # present and verify that it never enters the ROB.
        for _ in range(12):
            yield run | {"valid0": 1, "insn0": word(False, 0, 1),
                         "cmd_ready0": 1, "cmd_ready1": 1}
        return
    for index, (device, stall, delay) in enumerate(program):
        if index == 4:
            yield run | {"local_reset0": 1}
        accepted = False
        reply = None
        for tick in range(48):
            # Keep READY asserted after acceptance. A faulty second command
            # will transfer even if the correct response is still pending.
            ready = int(not stall)
            responding = tick == reply or (reply is None and ready and not delay)
            pins = run | {"cmd_ready0": 1, "cmd_ready1": 1, f"cmd_ready{device}": ready,
                          f"respond{device}": int(responding)}
            if rv and (responding or (reply is not None and tick == reply + 1)):
                pins["wb_ready"] = 0
            if not accepted:
                pins.update({"v0" if rv else "valid0": 1, "pc0": 4 * index,
                             "insn0": word(rv, device, index + 1)})
            row = yield pins
            pre = row["pre"]
            accepted |= bool(pre["take0" if rv else "ready0"])
            if pre[f"cmd_valid{device}"]:
                if stall:
                    stall -= 1
                elif reply is None:
                    reply = tick + delay
            if pre["retire" if rv else "commit0"]:
                break
        else:
            raise TimeoutError((index, row))
        yield run
        if removed:
            break
    for _ in range(4):
        yield run


def score(rows, rv, program, removed=False):
    counts = [0, 0]
    retired = 0
    token = None
    sent = None
    blocked = 0
    ack = None
    for row in rows[1:]:
        pre, post, pins, t = row["pre"], row["post"], row["drive"], row["cycle"]
        if removed and not rv:
            assert not pre["ready0"] and pre["empty"] and not pre["commit0"]
        if pins["local_reset0"]:
            counts[0] = 0
        if pins["v0" if rv else "valid0"] and pre["take0" if rv else "ready0"]:
            assert token is None and retired < len(program), ("unexpected dispatch", t)
            token = pre["tag0" if rv else "token0"]
        assert not pre["cmd_valid"] and not pre.get("commit1", 0), ("spurious event", t)
        for device in (0, 1):
            offer = pre[f"cmd_valid{device}"]
            if offer:
                assert not removed and token is not None and program[retired][0] == device, (
                    "wrong owner", t, device)
                if sent is not None:
                    raise AssertionError("repeat", t, device)
                if pins[f"cmd_ready{device}"]:
                    sent = t
                    counts[device] += 1
                else:
                    blocked += 1
            elif blocked and sent is None and program[retired][0] == device:
                raise AssertionError("withdrawn", t, device)
            if pins[f"respond{device}"] and sent is not None:
                ack = t
            if post[f"count{device}"] != counts[device]:
                raise AssertionError("premature" if offer and sent is None else "counter",
                                     t, device, post[f"count{device}"], counts[device])
        if pre["retire" if rv else "commit0"]:
            device, stall, delay = program[retired]
            assert token is not None and pre["token" if rv else "tag0"] == token, ("token", t)
            assert pre["pc" if rv else "retire_pc0"] == 4 * retired
            assert pre["insn" if rv else "retire_insn0"] == word(rv, device, retired + 1)
            assert pre["trap"] == int(removed), ("trap", t)
            if not removed:
                assert blocked == stall and ack is not None and ack - sent == delay, ("timing", t)
                assert not rv or t >= ack + 2, ("writeback stalled", t)
                assert pre["rd" if rv else "rd0"] == retired + 1
                assert pre["data" if rv else "data0"] == counts[device], ("result", t)
            retired += 1
            token = sent = ack = None
            blocked = 0
    assert retired == (0 if removed and not rv else len(program)) and token is None
    return counts


def execute(root, record, driver):
    from sim import native, replay_sv
    instance = record["instance"]
    source = next(item["path"] for item in instance["inputs"]
                  if item.get("module") == instance["top"].rsplit(".", 1)[0])
    args = [source, "--instance", "instance.json"]
    pins, trace = native(root, os.getenv("SYLC", "sylc"), args, driver)
    files = (root / "rtl/filelist.f").read_text().splitlines()
    (root / "filelist.f").write_text("".join(f"rtl/{file}\n" for file in files))
    return trace, replay_sv(root, instance["module"], pins, trace)


def exercise(lab, profile, root):
    rv = profile == "V11"
    root.mkdir()
    for name, program, devices, params in (
            ("both", PROGRAM, 2, []),
            ("second", [(1, 2, 3)], 1, ["CFU0=false", "ADD0=false"]),
            ("removed", [(0, 1, 2)], 0, ["CFU0=false", "CFU1=false", "ADD0=false", "ADD1=false"])):
        folder = root / name
        flags = [flag for option in params for flag in ("--param", option)]
        record = install(lab, profile, folder, *flags)
        assert sum(h["module"] == "CountCfu" for h in record["hierarchy"]) == devices
        traces = execute(folder, record, drive(rv, program, not devices))
        for rows in traces:
            counts = score(rows, rv, program, not devices)
        print(name, "cycles", len(rows), "counters", counts, flush=True)
        if name == "both":
            drives = [row["drive"] for row in traces[0]]
    install(lab, profile, root / "reinstalled", "--verify", root / "both/assembly.json")
    for name, (old, new) in MUTANTS.items():
        # Build actual changed Syl sources in a fresh package. Neither
        # the known-good lock nor the reference samples are modified.
        folder = root / name
        alternate = root / f"{name}-lab"
        (alternate / "extensions").mkdir(parents=True)
        for path in ("packages", "cores", "profiles"):
            (alternate / path).symlink_to(lab / path, target_is_directory=True)
        fx = (lab / "extensions/fx.syl").read_text()
        assert fx.count(old) == 1
        (alternate / "extensions/fx.syl").write_text(fx.replace(old, new))
        record = install(alternate, profile, folder)
        for rows in execute(folder, record, (pins for pins in drives)):
            try:
                score(rows, rv, PROGRAM)
            except AssertionError as err:
                if err.args[0] != name:
                    raise
                print("detected", err.args, flush=True)
            else:
                raise AssertionError(("undetected mutation", profile, name))


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--lab", type=Path, default=Path(os.getenv(
        "CPU_LAB", Path(__file__).resolve().parents[2])))
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    lab = args.lab.resolve()
    sys.path.insert(0, str(lab / "tools/matrix"))
    out = args.out.resolve()
    out.mkdir(parents=True)
    for host in ("V0", "V11"):
        root = out / f"{host}-decode"
        reservations(lab, root, host)
        reroute(lab, root, host)
    for profile in ("V11", "P"):
        exercise(lab, profile, out / profile)
