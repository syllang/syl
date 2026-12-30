"""Run a closed-loop workload, then replay every sampled port on Icarus."""
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
from threading import Timer

SYLC = os.environ.get("SYLC", "sylc")
LAB = Path(__file__).resolve().parents[2]
ROLES = {
    "V0": ("cores/inorder/v0.syl", "v0", ("V0Units", "KillableMulLo", "CountCfu", "FreezeDiv")),
    "P0": ("cores/ooo/p0.syl", "p0", ("P0Execute", "KillableMulLo", "CountCfu", "FreezeDiv")),
    "V0Units": ("bindings/v0.syl", "v0", ("KillableMulLo", "CountCfu", "FreezeDiv")),
    "V11Units": ("bindings/v11.syl", "v11", ("V0Units", "KillableMulLo", "CountCfu", "FreezeDiv")),
    "P0Execute": ("bindings/p0.syl", "p0", ("KillableMulLo", "CountCfu", "FreezeDiv")),
    "DmaTop": ("bindings/d.syl", "d", ("DmaClient", "DmaArbiter")),
}


def stage(folder, top, params, fault=None):
    source, binding, modules = ROLES[top]
    root = folder / "src"
    root.mkdir(parents=True)
    src = Path(source)
    dirs = ["dma"] if top == "DmaTop" else ["packages/mul", "extensions"]
    if src.parts[0] == "cores":
        dirs.append(src.parent)
    for sub in dirs:
        (root / sub).mkdir(parents=True)
        for item in (LAB / sub).glob("*.syl"):
            shutil.copyfile(item, root / sub / item.name)
    (root / "bindings").mkdir()
    name = f"bindings/{binding}.syl"
    shutil.copyfile(LAB / "manual" / name, root / name)
    if binding == "v11":
        shutil.copyfile(LAB / "manual/bindings/v0.syl", root / "bindings/v0.syl")
    if fault:
        old, new, *override = fault
        target = root / (override[0] if override else name)
        code = target.read_text()
        assert code.count(old) == 1
        target.write_text(code.replace(old, new))
    args = ["--package-root", "src", f"src/{source}", "--top", top]
    for key, value in params.items():
        args.extend(["--param", f"{key}={str(value).lower()}"])
    subprocess.run([SYLC, "emit", *args, "--source-map", "map.json", "--source-comments",
                    "--out", "design.sv"], cwd=folder, check=True, timeout=120)
    index = json.loads((folder / "map.json").read_text())
    symbols = {m["name"]: m["symbols"] for m in index["modules"]}
    for module in (top, *modules):
        assert any(s["kind"] == "module" and s["source"]["end_byte"] > s["source"]["start_byte"]
                   for s in symbols[module]), f"missing module location for {module}"
    mapped = [root / name, root / source]
    if binding == "v11":
        mapped.append(root / "bindings/v0.syl")
    if top != "DmaTop":
        mapped += [root / "packages/mul/killable_mul_lo.syl", root / "extensions/fx.syl"]
    for path in mapped:
        digest = hashlib.sha256(path.read_bytes()).hexdigest()
        assert any(s["sha256"] == digest and s["uri"] == path.as_uri() for s in index["sources"])
    return args


class Native:
    def __init__(self, folder, top, args):
        self.folder = folder
        self.top = top
        self.args = args
        self.steps = []

    def exchange(self, **request):
        if request:
            print(json.dumps(request), file=self.proc.stdin, flush=True)
        reply = json.loads(self.proc.stdout.readline())
        if request and not reply.get("ok"):
            raise RuntimeError(reply)
        return reply

    def __enter__(self):
        cmd = [SYLC, "sim", *self.args, "--interactive"]
        self.proc = subprocess.Popen(cmd, cwd=self.folder, text=True, stdin=subprocess.PIPE,
                                     stdout=subprocess.PIPE)
        self.timer = Timer(180, self.proc.kill)
        self.timer.start()
        try:
            meta = self.exchange()
            assert meta["top"] == self.top
            self.inputs, self.outputs = [
                {p["name"]: p["width"] for p in meta["ports"]
                 if p["direction"] == direction and not p["clock"]}
                for direction in ("in", "out")
            ]
            return self
        except BaseException:
            self.__exit__(True, None, None)
            raise

    def __exit__(self, exc, *unused):
        try:
            if exc:
                self.proc.kill()
            else:
                self.exchange(op="close")
        finally:
            self.proc.wait(timeout=10)
            self.timer.cancel()
            self.proc.stdin.close()
            self.proc.stdout.close()
            (self.folder / "stimulus.json").write_text(json.dumps(self.steps, indent=2))
        if not exc:
            assert self.proc.returncode == 0

    def tick(self, **inputs):
        assert inputs.keys() <= self.inputs.keys(), inputs.keys() - self.inputs.keys()
        drive = {k: f"{inputs.get(k, 0):0{width}b}" for k, width in self.inputs.items()}
        pre = self.exchange(op="step", drive=drive, read=list(self.outputs))["values"]
        post = self.exchange(op="step", clocks=["clk"], read=list(self.outputs))["values"]
        # Initial state before the synchronous reset edge is unspecified.
        if not self.steps:
            assert inputs["rst"]
            pre = {}
        self.steps.extend([dict(drive=drive, expect=pre), dict(clocks=["clk"], expect=post)])
        return {k: int(bits, 2) for k, bits in pre.items()}

    def replay(self):
        subprocess.run([SYLC, "sim", *self.args, "--stimulus", "stimulus.json",
                        "--vcd", "native.vcd"], cwd=self.folder, check=True,
                       timeout=180, stdout=subprocess.DEVNULL)
        lines = ["module bench;", "reg clk = 0;"]
        for kind, ports in [("reg", self.inputs), ("wire", self.outputs)]:
            lines.extend(f"{kind} [{w-1}:0] {k};" for k, w in ports.items())
        lines.extend([f"{self.top} dut(.*);", "initial begin",
                      '$dumpfile("rtl.vcd"); $dumpvars(0,bench);'])
        for i, step in enumerate(self.steps):
            for key, bits in step.get("drive", {}).items():
                lines.append(f"{key} = {len(bits)}'b{bits};")
            lines.append("clk=1; #1;" if i % 2 else "#1;")
            for key, bits in step["expect"].items():
                int(bits, 2)  # an unknown bit must fail even if the RTL agrees
                lines.append(f"if ({key} !== {len(bits)}'b{bits}) "
                             f'$fatal(1,"step {i} {key} wanted {bits}, got %b",{key});')
            if i % 2:
                lines.append("clk=0; #1;")
        lines.extend(["$finish;", "end", "endmodule"])
        (self.folder / "bench_test.sv").write_text("\n".join(lines) + "\n")
        with (self.folder / "compile.log").open("w") as stream:
            subprocess.run(["iverilog", "-g2012", "-s", "bench", "-o", "bench.vvp",
                            "design.sv", "bench_test.sv"], cwd=self.folder, stderr=stream,
                           timeout=120, check=True)
        subprocess.run(["vvp", "bench.vvp"], cwd=self.folder, timeout=120, check=True)
        for wave in ("native.vcd", "rtl.vcd"):
            assert b"$enddefinitions" in (self.folder / wave).read_bytes()
