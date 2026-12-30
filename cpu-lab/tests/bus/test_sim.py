"""Capture one native run and replay the full pin trace against emitted RTL."""
import json
import os
from pathlib import Path
import subprocess as sp

ROOT = Path(__file__).resolve().parents[2]
SYLC = os.getenv("SYLC", "sylc")


class Sim:
    def __init__(self, directory, top, source, **params):
        self.top = top
        self.path = directory / (top + "-" + "-".join(map(str, params.values())))
        self.path.mkdir(parents=True, exist_ok=True)
        self.args = ["--package-root", str(ROOT), "--top", top, str(ROOT / source)]
        for key, value in params.items():
            self.args += ["--param", f"{key}={value}"]
        self.proc = sp.Popen([SYLC, "sim", "--interactive", *self.args],
                             stdin=sp.PIPE, stdout=sp.PIPE, text=True)
        greeting = json.loads(self.proc.stdout.readline())
        (self.path / "config.json").write_text(json.dumps(greeting, indent=2))
        self.inputs, self.outputs = {}, {}
        for p in greeting["ports"]:
            if not p["clock"]:
                pins = self.inputs if p["direction"] == "in" else self.outputs
                pins[p["name"]] = p["width"]
        self.events = (self.path / "trace.jsonl").open("w", buffering=1)
        self.count = 0
        self.tick(rst=1)

    def send(self, **kw):
        print(json.dumps(kw), file=self.proc.stdin, flush=True)
        reply = json.loads(self.proc.stdout.readline())
        assert reply["ok"], (self.count, reply)
        return reply

    def tick(self, **drive):
        assert not drive.keys() - self.inputs.keys(), drive.keys() - self.inputs.keys()
        full = dict.fromkeys(self.inputs, 0) | drive
        read = list(self.outputs) if self.count else []
        ans = self.send(op="step", drive={k: format(v, "b") for k, v in full.items()}, read=read)
        outputs = {k: int(v, 2) for k, v in ans["values"].items()}
        print(json.dumps({"cycle": self.count, "drive": full, "sample": outputs}), file=self.events)
        self.send(op="step", clocks=["clk"])
        self.count += 1
        return full | outputs

    def finish(self):
        self.send(op="close")
        assert self.proc.wait(timeout=10) == 0
        self.events.close()
        self.replay()
        print(f"{self.path.name} native + RTL matched {self.count} edges")

    def replay(self):
        sp.run([SYLC, "emit", *self.args, "--out", "design.sv"], cwd=self.path, check=True)
        widths = self.inputs | self.outputs
        lines = ["module test;", "reg clk=0;"]
        for key, width in widths.items():
            kind = "reg" if key in self.inputs else "wire"
            lines.append(f"{kind} [{width-1}:0] {key};")
        lines.append(f"reg [{sum(self.inputs.values()) - 1}:0] vector;")
        lines += [self.top + " dut(.*);", "integer f, n;",
                  'initial begin f=$fopen("vectors.txt","r");',
                  f"for(n=0;n<{self.count};n=n+1) begin",
                  'if ($fscanf(f,"%h",vector)!=1) $fatal;',
                  "{" + ",".join(self.inputs) + "}=vector;",
                  '#1; $display("%h",{' + ",".join(self.outputs) + '});',
                  "#1; clk=1; #1; clk=0; end $finish; end endmodule"]
        (self.path / "test.sv").write_text("\n".join(lines))
        rows = [json.loads(line) for line in (self.path / "trace.jsonl").read_text().splitlines()]
        with (self.path / "vectors.txt").open("w") as f:
            for row in rows:
                bits = "".join(format(row["drive"][k], f"0{w}b") for k, w in self.inputs.items())
                print(format(int(bits, 2), "x"), file=f)
        sp.run(["iverilog", "-g2012", "-s", "test", "-o", "run", "test.sv", "design.sv"],
               cwd=self.path, check=True)
        actual = sp.check_output(["vvp", "run"], cwd=self.path, text=True).splitlines()
        assert len(actual) >= self.count
        for i, row in enumerate(rows[1:], 1):
            value = int(actual[i], 16)
            for k, w in reversed(self.outputs.items()):
                got = value & ((1 << w) - 1)
                assert got == row["sample"][k], (self.top, i, k, got, row["sample"][k])
                value >>= w
