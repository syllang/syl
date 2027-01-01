"""Cross-check bundle updates on native four-state simulation and Icarus RTL."""

import argparse
import json
import random
import re
import subprocess
import tempfile
from pathlib import Path

SEED = 20261230
SOURCE = Path(__file__).with_suffix(".syl").resolve()
INPUTS = {"r": 84, "fault": 1, "result": 32, "d": 90}
OUTPUTS = {f"{prefix}_{kind}": width
           for prefix, width in (("rob", 84), ("dma", 90))
           for kind in ("full", "map", "cell", "reg")}
OUTPUTS.update(swapped=84, chained=84)


def samples():
    rng = random.Random(SEED)

    def bits(width):
        return "".join(rng.choices("01xz", k=width))

    for step in range(256):
        row = "01xz"[step] * 84 if step < 4 else bits(84)
        fault = "01xz"[step % 4]
        result = bits(32)
        src = 0xfffffffc if step == 0 else rng.randrange(2**30) * 4
        dst = rng.randrange(2**30) * 4
        words = 1 if step % 4 == 0 else rng.randint(2, 65535)
        channel = bits(8)
        desc = f"{src:032b}{dst:032b}{words:016b}" + channel + "10"
        updated = row[:43] + "1" + fault + row[45:52] + result
        advanced = (f"{(src+4) % 2**32:032b}{(dst+4) % 2**32:032b}{words-1:016b}"
                    + channel + ("01" if words == 1 else "10"))
        expected = {port: updated if port.startswith("rob") else advanced for port in OUTPUTS}
        expected["swapped"] = row[:43] + row[51] + row[44:51] + row[43] + row[52:]
        expected["chained"] = updated[:51] + "0" + updated[52:]
        yield dict(r=row, fault=fault, result=result, d=desc), expected


def run(*command, data=None):
    return subprocess.run(command, check=True, text=True, input=data,
                          capture_output=True, timeout=90).stdout


def native(sylc, vectors):
    requests = "".join(json.dumps(dict(op="step", drive=drive, clocks=["clk"], read=list(OUTPUTS)))
                       + "\n" for drive, _ in vectors)
    rows = run(sylc, "sim", SOURCE.name, "--top", "Check", "--interactive", data=requests)
    ready, *samples_out = map(json.loads, rows.splitlines())
    assert ready["event"] == "ready" and len(samples_out) == len(vectors)
    for step, ((_, expected), response) in enumerate(zip(vectors, samples_out)):
        assert response["ok"], response
        for name, value in expected.items():
            actual = response["values"][name].lower()
            assert value == actual, (step, name, value, actual)


def rtl(sylc, vectors, root):
    mapping = root / "source.json"
    run(sylc, "build", SOURCE.name, "--top", "Check", "--out-dir", root, "--source-map", mapping)
    design = root / "Check.sv"
    source = design.read_text()
    assert len(re.findall(r"^  reg ", source, flags=re.M)) == source.count("always @") == 2
    assert source.count("assign syl_update_") == 1
    assert "syl_update_0" in mapping.read_text()
    data = root / "vectors.mem"
    data.write_text("".join("".join(drive.values()) + "".join(expected.values()) + "\n"
                            for drive, expected in vectors))
    declarations = "".join(f"reg [{w-1}:0] {p};\n" for p, w in INPUTS.items())
    declarations += "".join(f"wire [{w-1}:0] {p};\n" for p, w in OUTPUTS.items())
    bench = root / "test.sv"
    bench.write_text(f"""module tb;
reg clk = 0;
integer i;
{declarations}
reg [{sum(OUTPUTS.values())-1}:0] expected;
reg [{sum(INPUTS.values())+sum(OUTPUTS.values())-1}:0] vectors [0:{len(vectors)-1}];
Check dut(.*);
initial begin
    $readmemb("{data}", vectors);
    for (i = 0; i < {len(vectors)}; i = i + 1) begin
        {{{','.join(INPUTS)},expected}} = vectors[i];
        #1 clk = 1;
        #1 if ({{{','.join(OUTPUTS)}}} !== expected) $fatal(1, "mismatch at %0d", i);
        clk = 0;
    end
    $display("PASS");
end
endmodule
""")
    run("iverilog", "-g2012", "-s", "tb", "-o", root / "test", design, bench)
    assert "PASS" in run("vvp", root / "test")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("sylc", type=Path)
    compiler = parser.parse_args().sylc.resolve()
    import os
    os.chdir(SOURCE.parent)
    run(compiler, "fmt", "--check", SOURCE.name)
    vectors = list(samples())
    native(compiler, vectors)
    with tempfile.TemporaryDirectory() as work:
        rtl(compiler, vectors, Path(work))
    print(f"PASS seed={SEED}, {len(vectors)} steps each on native and RTL, 10 outputs")
