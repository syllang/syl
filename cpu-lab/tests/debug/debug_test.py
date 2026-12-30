"""Exercise actual simulation, comparison, saved instance and stdio inspection."""

import json
import os
from pathlib import Path
from shutil import which
import subprocess
import sys
import tempfile

LAB = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(LAB))
import events

SYLC = os.environ.get("SYLC") or which("sylc-c") or "sylc"
LSP = os.environ.get("SYL_LSP", "syl_lsp")


def cli(*options, error=None):
    result = subprocess.run([sys.executable, "-IB", LAB / "tools/debug", *options],
                            text=True, capture_output=True, timeout=90)
    if error:
        assert result.returncode and error in result.stderr, result
    else:
        assert result.returncode == 0, result.stderr
        return json.loads(result.stdout)


class Simulation:
    def __init__(self, root, source, out):
        self.server = subprocess.Popen(
            [SYLC, "sim", "--interactive", "--instance", out / "instance.json",
             "--package-root", root, source], cwd=root,
            stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
        ports = json.loads(self.server.stdout.readline())["ports"]
        self.outputs = [p["name"] for p in ports if p["direction"] == "out"]
        self.inputs = {p["name"]: 0 for p in ports if p["direction"] == "in" and not p["clock"]}

    def step(self, **options):
        print(json.dumps(dict(op="step", **options)), file=self.server.stdin, flush=True)
        reply = json.loads(self.server.stdout.readline())
        assert reply["ok"], reply
        return {key: int(value, 2) for key, value in reply["values"].items()}

    def cycle(self, **inputs):
        drive = {key: format(value, "b") for key, value in (self.inputs | inputs).items()}
        if inputs.get("rst"):
            self.step(drive=drive, clocks=["clk"])
            return {}
        out = self.step(drive=drive, read=self.outputs)
        self.step(clocks=["clk"])
        return out

    def close(self):
        self.server.stdin.close()
        assert self.server.wait(timeout=10) == 0
        self.server.stdout.close()


def failure(path, capture, expected, actual):
    path.mkdir()
    header = events.header(design=capture["design"], image="probe", seed=0, model="syl",
                           config=dict(debug_build=capture["debug_build"]), tool="sylc")
    events.write(path / "expected", dict(header, model="oracle"), expected)
    events.write(path / "actual", header, actual)
    prefix = path / "prefix"
    report = events.compare(path / "expected", path / "actual", prefix=prefix)
    assert report["code"] == "DIFF", report
    evidence = cli("seal", "--failure", prefix)["evidence"]
    return ["--failure", prefix, "--evidence", evidence]


def change(path, args, error):
    original = path.read_bytes()
    mode = path.stat().st_mode
    path.chmod(0o644)
    path.write_bytes(original + b" ")
    cli(*args, error=error)
    path.write_bytes(original)
    path.chmod(mode)


def run(root):
    source = root / "test.syl"
    source.write_text("""cell Counter(clk: in Clock, rst: in Reset<Sync, ActiveHigh>,
             x: in UInt<32>, token: out UInt<32>, q: out UInt<32>) {
        reg seq: UInt<32> reset(rst, 0)
        next seq := seq + 1
        token := seq
        q := x + seq
    }
""")
    bindings = root / "bindings.json"
    bindings.write_text(json.dumps(dict(package="counter@1", probes=[
        dict(slot=0, stage="execute", install="adder", signal="q", reason="fixed lane")])))
    lock = root / "dependencies.lock"
    lock.write_text("counter@1")
    out = root / "build"
    options = ["--root", root, "--source", source, "--out", out, "--bindings", bindings,
               "--pin", lock]
    original = bindings.read_text()
    bindings.write_text(json.dumps(dict(probes=[])))
    cli("capture", "--top", "Counter", *options, error="invalid contribution manifest")
    bindings.write_text(original)
    saved = cli("capture", "--top", "Counter", *options)
    sim = Simulation(root, source, out)
    sim.cycle(rst=1)
    observed = []
    reference = []
    for order in range(2):
        response = sim.cycle(x=3)
        token = f"epoch0:{response['token']}"
        debug = [events.debug(0, token, stage) for stage in ("accept", "execute", "commit")]
        item = events.commit(0, order, token, 8, 0x300093, 12, gpr=[1, response["q"]])
        observed.append(events.frame(order, inputs={"x": 3}, arch=[item], debug=debug))
        reference.append(events.frame(order, arch=[dict(item, gpr=[1, 3])]))
    sim.close()
    prefix = failure(root / "diff", saved, reference, observed)
    args = ["explain", *options, *prefix]
    report = cli(*args, "--lsp", LSP)
    hit, = report["hits"]
    assert hit["key"]["install"] == "adder"
    assert report["failure"]["observed"]["order"] == 1
    assert all(i["token"] == "epoch0:1" for i in report["timeline"])
    assert hit["event"]["cycle"] == 1 and hit["declaration"]["uri"] == source.as_uri()
    assert hit["drivers"] and hit["rtl"]["range"]["start"]["line"] > 0
    for path in [out / name for name in ("design.sv", "rtl.json", "instance.json")]:
        assert path.stat().st_mode & 0o222 == 0
        change(path, args, "stale build")
    for path in (bindings, lock):
        change(path, args, "stale build")
    change(source, args, "instance mismatch")
    for name in ("reference.jsonl", "actual.jsonl", "failure.json"):
        change(prefix[1] / name, args, "changed failure evidence")
    for stage, missing in ((None, "dynamic probe"), ("other", "binding")):
        frames = [dict(row, debug=[] if not stage else
                       [events.debug(0, row["arch"][0]["token"], stage)]) for row in observed]
        other = failure(root / missing, saved, reference, frames)
        result = cli("explain", *options, *other)
        assert result["missing"] == missing and not result["hits"]
    (out / "rtl.json").unlink()
    cli(*args, error="rtl.json")


def images(root):
    source = root / "rom_test.syl"
    source.write_text("""cell Rom(clk: in Clock) -> q: UInt<8> {
        @mem_init_file("fw.hex")
        mem words: [4] UInt<8>
        q := mem_read_comb(words, 2)
    }
""")
    image = root / "firmware.hex"
    image.write_text("@2 5a")
    bindings = root / "bindings.json"
    options = ["--root", root, "--source", source, "--bindings", bindings]
    cli("capture", "--top", "Rom", "--out", root / "no-pin", *options,
        error="missing image pin")
    options.extend(["--resource", "fw.hex=firmware.hex", "--out", root / "rom"])
    saved = cli("capture", "--top", "Rom", *options)
    item = events.commit(0, 0, "rom-0", 0, 0, 4, gpr=[1, 0x5a])
    prefix = failure(root / "image-diff", saved,
                     [events.frame(0, arch=[dict(item, gpr=[1, 0])])],
                     [events.frame(0, arch=[item])])
    cli("explain", *options, *prefix)
    image.write_text("@2 5b")
    cli("explain", *options, *prefix, error="instance mismatch")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as tmp:
        run(Path(tmp).resolve())
        images(Path(tmp).resolve())
    print("PASS same PC, physical token, native CLI/LSP, absent probes and stale inputs")
