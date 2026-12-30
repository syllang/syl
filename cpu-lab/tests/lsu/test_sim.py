"""One pre-edge trace, checked in Syl and replayed through Icarus."""
import json
import os
from pathlib import Path
import subprocess as sp

LAB = Path(__file__).resolve().parents[2]
SYLC = os.environ.get("SYLC", "sylc")


class Simulation:
    def __init__(self, source, top, out, **params):
        self.out = Path(out).resolve()
        self.out.mkdir(parents=True, exist_ok=True)
        self.project = [str(source), "--top", top, "--package-root", "."]
        for name, value in params.items():
            self.project.extend(["--param", f"{name}={value}"])
        self.top = top
        self.process = sp.Popen([SYLC, "sim", *self.project, "--interactive"],
                                stdin=sp.PIPE, stdout=sp.PIPE, text=True, cwd=LAB)
        greeting = json.loads(self.process.stdout.readline())
        print(top, greeting["source_sha256"])
        self.inputs = {}
        self.outputs = {}
        for port in greeting["ports"]:
            if not port["clock"]:
                group = self.inputs if port["direction"] == "in" else self.outputs
                group[port["name"]] = port["width"]
        self.trace = (self.out / "trace.jsonl").open("w")
        self.vectors = (self.out / "vectors.txt").open("w")
        self.cycle = 0
        self.rpc(op="step", drive=self.drive(dict(rst=1)), clocks=["clk"])

    def rpc(self, **obj):
        print(json.dumps(obj), file=self.process.stdin, flush=True)
        answer = json.loads(self.process.stdout.readline())
        assert answer.get("ok"), answer
        return answer

    def drive(self, inputs):
        assert inputs.keys() <= self.inputs.keys(), inputs.keys() - self.inputs.keys()
        return {k: format(inputs.get(k, 0), f"0{width}b") for k, width in self.inputs.items()}

    def tick(self, **inputs):
        drive = self.drive(inputs)
        raw = self.rpc(op="step", drive=drive, read=list(self.outputs))["values"]
        outputs = {k: int(raw[k], 2) for k in self.outputs}
        print(json.dumps(dict(cycle=self.cycle, inputs=inputs, outputs=outputs)), file=self.trace)
        print("".join(drive.values()), "".join(raw[k] for k in self.outputs), file=self.vectors)
        self.rpc(op="step", clocks=["clk"])
        self.cycle += 1
        return outputs

    def replay(self):
        self.trace.close()
        self.vectors.close()
        self.rpc(op="close")
        assert self.process.wait() == 0
        sp.run([SYLC, "emit", *self.project, "--out", self.out / "dut.sv"], cwd=LAB, check=True)
        names = lambda group: "{" + ", ".join(group) + "}"
        lines = ["module test;", "reg clk = 0;"]
        for group, kind in [(self.inputs, "reg"), (self.outputs, "wire")]:
            lines.extend(f"{kind} [{bits-1}:0] {k};" for k, bits in group.items())
        lines.append(f"""
{self.top} dut(.*);
reg [{sum(self.outputs.values())-1}:0] expected;
reg [{sum(self.inputs.values())-1}:0] stimulus;
integer file, i;
initial begin
    file = $fopen("vectors.txt","r");
    $dumpfile("test.vcd");
    $dumpvars(0,test);
    {names(self.inputs)} = 0;
    rst = 1;
    #5 clk = 1; #5 clk = 0;
    for (i=0; i<{self.cycle}; i=i+1) begin
        if ($fscanf(file,"%b %b", stimulus, expected) != 2) $fatal(1,"vector %d", i);
        {names(self.inputs)} = stimulus;
        #4;
        if ({names(self.outputs)} !== expected)
            $fatal(1,"cycle %0d expected %h observed %h", i, expected, {names(self.outputs)});
        #1 clk = 1; #5 clk = 0;
    end
    $display("PASS {self.top} native vs RTL %0d cycles", i);
    $finish;
end
endmodule
""")
        (self.out / "test.sv").write_text("\n".join(lines))
        sp.run(["iverilog", "-g2012", "-s", "test", "-o", "test.vvp", "dut.sv", "test.sv"],
               cwd=self.out, check=True)
        sp.run(["vvp", "test.vvp"], cwd=self.out, check=True)
