"""Reference back end smoke test on actual RV byte streams with split fetch."""
import json
import subprocess
from test_v1 import BASE, LAB, SYLC, params, reference
from test_faults import words


def run(x, queue):
    cfg = dict(params(x, True, True, True, True, True, True),
               QUEUE=queue, RF=int(queue), LATENCY=6 if queue else 1)
    args = [SYLC, "sim", "--interactive", "--package-root", LAB,
            LAB/"cores/riscv/v1.syl", "--top", "V1"]
    for k, v in cfg.items():
        args.extend(["--param", f"{k}={str(v).lower()}"])
    # Two independent C.LI, C.NOP, then a stream starting at offset 6.
    image = bytes.fromhex("8d4011410100") + words(
        0x022083b3, 0x01300393, 0x00138413, 0x022403b3, 0x02238433,
        0x022404b3, 0x00848533, 0x029405b3, 0x02900613, 0x100073)
    expected = reference(image, x)
    got = []
    regs = [0]*32
    with subprocess.Popen(args, text=True, stdin=subprocess.PIPE, stdout=subprocess.PIPE) as proc:
        def call(**request):
            print(json.dumps(request), file=proc.stdin, flush=True)
            reply = json.loads(proc.stdout.readline())
            assert reply["ok"], reply
            return reply.get("values")

        ready = json.loads(proc.stdout.readline())
        assert ready["event"] == "ready", ready
        drive = dict.fromkeys(("idata ifault dr rdata dfault sys_ok sys_data redirect target "
                               "invalidate ipage dpage fp_ok fp_store fp_write_x fp_result").split(), "0")
        drive.update(boot=f"{BASE:b}", rst="1", ir="1")
        call(op="step", drive=drive, clocks=["clk"])
        ports = "exception cause tval retire pc insn rd data retire1 pc1 insn1 rd1 data1".split()
        for cycle in range(200):
            front = call(op="step", drive={"rst":"0"}, read=["iv","ia"])
            off = int(front["ia"], 2)-BASE
            word = int.from_bytes(image[off:off+4], "little") if front["iv"] == "1" else 0
            values = call(op="step", drive={"idata":f"{word:b}"}, read=ports)

            def read(name):
                return int(values[name], 2)

            for suffix in ("", "1"):
                if read("retire"+suffix):
                    rd = read("rd"+suffix)
                    if rd:
                        regs[rd] = read("data"+suffix)
                    got.append(("R", read("pc"+suffix), read("insn"+suffix), regs.copy()))
            if read("exception"):
                got.append(("T", read("pc"), read("cause"), read("tval")))
                break
            call(op="step", clocks=["clk"])
        call(op="close")
        assert not proc.stdout.read()
        assert proc.wait(timeout=5) == 0
    assert got == expected, (cfg, got, expected)
    print(f"PASS native X={x} QUEUE={queue} events={len(got)} cycles={cycle}")


if __name__ == "__main__":
    for width in (32, 64):
        for queued in (False, True):
            run(width, queued)
