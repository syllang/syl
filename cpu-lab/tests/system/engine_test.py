"""Join settled Syl modules on one edge, then replay their pins on a wired SV top."""

from pathlib import Path
import json
import os
import re
import subprocess
import sys

SYSTEM = Path(__file__).resolve().parents[2] / "soc" / "system"
sys.path.insert(0, str(SYSTEM))
from build import KINDS, build, sources
CLOCK = "clk"
TO_CPU = ("cmd_ready", "rsp_valid", "rsp_id", "rsp_data", "rsp_err")
TO_BOARD = ("cmd_valid", "cmd_addr", "cmd_data", "cmd_write", "cmd_id", "cmd_mask", "rsp_ready")
POST = ("halted", "fault", "busy", "done", "dma_error")


class Native:
    def __init__(self, top, flags, out):
        self.top = top
        self.out = out
        self.flags = [os.environ.get("SYLC", "sylc"), *flags]
        self.log = (out / f"{top}.log").open("w")
        self.process = subprocess.Popen([self.flags[0], "sim", *self.flags[1:], "--interactive"],
                                        text=True, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                        stderr=self.log)
        hello = self.read()
        if hello["event"] != "ready" or hello["schema_version"] != 1:
            raise RuntimeError(hello)
        self.digest = hello["source_sha256"]
        self.inputs = {}
        self.outputs = {}
        for port in hello["ports"]:
            if not port["clock"]:
                table = self.inputs if port["direction"] == "in" else self.outputs
                table[port["name"]] = port["width"]

    def read(self):
        line = self.process.stdout.readline()
        if not line:
            raise RuntimeError(f"{self.top} terminated, see {self.log.name}")
        return json.loads(line)

    def request(self, **request):
        self.process.stdin.write(json.dumps(request) + "\n")
        self.process.stdin.flush()
        reply = self.read()
        if not reply["ok"]:
            raise RuntimeError(reply)
        return reply.get("values", {})

    def step(self, data, edge=False):
        drives = {name: data[name] if isinstance(data[name], str) else format(data[name], "b")
                  for name in self.inputs}
        return self.request(op="step", clocks=[CLOCK] if edge else [], drive=drives,
                            read=list(self.outputs))

    def close(self):
        try:
            if self.process.poll() is None:
                self.request(op="close")
                if self.process.wait(timeout=15):
                    raise RuntimeError(self.log.name)
        finally:
            self.process.stdin.close()
            self.process.stdout.close()
            self.log.close()

def sample(row, names):
    values = {}
    for key in names:
        if not re.fullmatch("[01]+", row[key]):
            raise AssertionError(f"{key} contains unknown bits: {row[key]}")
        values[key] = int(row[key], 2)
    return values


def select_signals(row):
    keys = ["cmd_valid", "cmd_ready", "rsp_valid", "rsp_ready", "fetch",
            "retire", "ready", "dma_req", "dma_rsp", "ram_valid", "tx_valid", "rx_ready", *POST]
    for valid, fields in [
        ("cmd_valid", ["cmd_addr", "cmd_id", "cmd_data", "cmd_write", "cmd_mask"]),
        ("rsp_valid", ["rsp_data", "rsp_id", "rsp_err"]),
        ("dma_req", ["dma_id", "dma_addr", "dma_data", "dma_write"]),
        ("dma_rsp", ["dma_return", "dma_value"]),
        ("ram_valid", ["ram_bank", "ram_word", "ram_wdata", "ram_mask", "ram_write"]),
        ("tx_valid", ["tx_data"]),
        ("retire", ["token", "pc", "insn", "next_pc", "rd", "result", "trap"]),
    ]:
        if row[valid] == "1":
            keys.extend(fields)
    return sample(row, keys)


class Engine:
    def __init__(self, args, host, out):
        lab = args.lab.resolve()
        self.lab = lab
        self.flags = sources(lab, args.bindings.resolve(), host, not args.no_add4)
        self.board = Native("BoardIo", self.flags["BoardIo"], out)
        self.cpu = Native("SystemHost", self.flags["SystemHost"], out)
        self.outputs = self.cpu.outputs | self.board.outputs
        self.inputs = {k: v for k, v in (self.cpu.inputs | self.board.inputs).items()
                       if k not in self.outputs}
        self.rows = []
        self.out = out

    def cycle(self, pins, memory):
        # BusClient has registered response state and registered occupancy.
        # BoardTarget's SRAM address also comes exclusively from state.
        a = self.board.step(pins | dict.fromkeys(TO_BOARD, 0))
        if a["ram_valid"] == "1":
            addr = physical(sample(a, ["ram_bank", "ram_word"]))
            pins["ram_rdata"] = memory.get(addr, 0)
        # Relay even currently invalid pins. A receiver can use the
        # candidate ID to advertise readiness before validity rises.
        cpu_inputs = pins | {key: a[key] for key in TO_CPU}
        c = self.cpu.step(cpu_inputs)
        board_inputs = pins | {key: c[key] for key in TO_BOARD}
        b = self.board.step(board_inputs)
        if any(a[k] != b[k] for k in [*TO_CPU, "ram_valid", "ram_bank", "ram_word"]):
            raise AssertionError("combinational dependency across registered bridge")
        before = select_signals(c | b)
        after = sample(self.cpu.step(cpu_inputs, True) | self.board.step(board_inputs, True), POST)
        self.rows.append((pins, before, after))
        return before, after

    def close(self):
        self.cpu.close()
        self.board.close()
        with (self.out / "pins.jsonl").open("w") as trace:
            for row in self.rows:
                print(json.dumps(row), file=trace)

    def replay(self):
        build(self.lab, self.flags, self.out)
        (self.out / "ports.json").write_text(json.dumps([self.inputs, self.outputs]))
        replay(self.out, self.inputs, self.outputs, self.rows)


def physical(row):
    return 0x80000000 + (row["ram_bank"] << 22) + (row["ram_word"] << 2)


def replay(out, inputs, outputs, rows, *, memory=None):
    width = sum(inputs.values())
    with (out / "vectors.txt").open("w") as vectors:
        for pins, _, _ in rows:
            print("".join(format(pins[k], f"0{w}b") for k, w in inputs.items()), file=vectors)
    ports = [f"reg [{w-1}:0] {k};" for k, w in inputs.items()]
    ports += [f"wire [{w-1}:0] {k};" for k, w in outputs.items()]
    peer = checks = finish = ""
    if memory:
        # The trace is an oracle only. The actual response comes from RAM.
        rename = {"ram_ready": "expected_ready", "ram_rdata": "expected_data"}
        ports = [f"reg [{w-1}:0] {rename.get(k, k)};" for k, w in inputs.items()] + [
            f"wire [{w-1}:0] {k};" for k, w in outputs.items()]
        ports.extend(["wire ram_ready;", "wire [31:0] ram_rdata;"])
        peer = f"{memory} ram(.*);"
        checks = """
        if (!rst && ram_ready !== expected_ready) $fatal(1, "wrong RAM wait");
        if (ram_valid && ram_ready && !ram_write && !ram_err && ram_rdata !== expected_data)
            $fatal(1, "wrong RAM data at %h:%h", ram_bank, ram_word);"""
        finish = '`include "check_memory.svh"'
        lhs = ", ".join(rename.get(k, k) for k in inputs)
    else:
        lhs = ", ".join(inputs)
    rhs = ", ".join(outputs)
    (out / "system_test.sv").write_text(f"""module test;
reg clk = 0;
{chr(10).join(ports)}
System system_dut(.*);
{peer}
integer fd;
reg [{width-1}:0] row;
initial begin
    $dumpfile("system.vcd");
    $dumpvars(1, system_dut);
    fd = $fopen("vectors.txt", "r");
    while ($fscanf(fd, "%b", row) == 1) begin
        {{{lhs}}} = row;
        #5 $display("sample %b", {{{rhs}}});
        {checks}
        clk = 1;
        #5 $display("sample %b", {{{rhs}}});
        clk = 0;
    end
    {finish}
    $finish;
end
endmodule
""")
    with (out / "compile.log").open("w") as log:
        subprocess.run(["iverilog", "-g2012", "-s", "test", "-o", "sim", "-f",
                        "filelist.f", "system_test.sv", *(["memory_test.sv"] if memory else [])],
                       cwd=out, check=True, stdout=log, stderr=subprocess.STDOUT, timeout=90)
    text = subprocess.check_output(["vvp", "sim"], cwd=out, text=True, timeout=120)
    (out / "rtl.log").write_text(text)
    lines = [line.removeprefix("sample ") for line in text.splitlines() if line.startswith("sample ")]
    if len(lines) != 2 * len(rows) or "ERROR:" in text:
        raise AssertionError("RTL sample count or assertion failure")
    for step, line in enumerate(lines):
        expected = rows[step // 2][1 + step % 2]
        for name, width in outputs.items():
            field, line = line[:width], line[width:]
            if name in expected and field != format(expected[name], f"0{width}b"):
                raise AssertionError(f"step {step} {name}: RTL {field} != native {expected[name]}")
