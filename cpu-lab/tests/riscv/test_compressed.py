"""Check the complete 16-bit encoding space against LLVM's RISC-V decoder."""
import os
from pathlib import Path
import re
import subprocess
import tempfile

LAB = Path(os.getenv("LAB", Path(__file__).resolve().parents[2]))
SYLC = os.getenv("SYLC", "sylc")
HALVES = [h for h in range(65536) if h & 3 != 3]


def decode(width, codes, size):
    src = "".join(" ".join(f"0x{b:02x}" for b in code.to_bytes(size, "little"))+"\n"
                  for code in codes)
    proc = subprocess.run(["llvm-mc", "--disassemble", f"-triple=riscv{width}",
                           "-mattr=+c,+d,+f"], input=src, text=True,
                          capture_output=True, check=True)
    bad = {int(n) for n in re.findall(r"<stdin>:(\d+):\d+: warning: invalid", proc.stderr)}
    good = iter(proc.stdout.splitlines())
    result = ["" if i in bad else " ".join(next(good).split())
              for i in range(1, len(codes)+1)]
    assert next(good, None) is None
    return result


def expanded_text(p):
    # LLVM retains the C mnemonic on hints, and formats C.MV as MV
    # even though the ISA expands it to ADD with rs1=x0.
    op, _, args = p.partition(" ")
    dst, _, rhs = args.partition(", ")
    if op == "unimp":
        return ""
    if op == "c.li":
        return "nop" if rhs == "0" else f"li {args}"
    if op == "c.lui":
        return f"lui {args}"
    if op == "c.nop":
        return f"li zero, {args}"
    if op == "c.addi":
        return f"mv {dst}, {dst}"
    if op in {"c.slli", "c.srli", "c.srai"}:
        return f"{op[2:]} {dst}, {dst}, {rhs}"
    if op in {"mv", "c.mv", "c.add"}:
        return f"add {dst}, zero, {rhs}"
    return p


def compare(width, words):
    packed = decode(width, HALVES, 2)
    expanded = decode(width, [w or 0x13 for w in words], 4)
    mismatches = []
    for h, word, p, e in zip(HALVES, words, packed, expanded, strict=True):
        if not word:
            e = ""
        if expanded_text(p) != e:
            mismatches.append((hex(h), hex(word), p, e))
    assert not mismatches, (width, len(mismatches), mismatches[:8])
    print(f"PASS RV{width} expanded={sum(bool(w) for w in words)} total={len(HALVES)}")


def main(folder):
    subprocess.run([SYLC, "emit", "--top", "Expand", LAB/"cores/riscv/compressed.syl",
                    "--out", folder/"expand.sv"], check=True)
    (folder/"test_expand.sv").write_text("""
module test_expand;
  reg [15:0] h;
  reg wide;
  wire [31:0] word;
  integer i;
  Expand dut (.h, .wide, .word);
  initial for (i=0; i<131072; i=i+1) begin
    {wide,h}=i;
    #1;
    if (h[1:0]!=3) $display("%h",word);
  end
endmodule
""")
    subprocess.run(["iverilog", "-g2012", "-s", "test_expand", "-o", "test_sim",
                    "test_expand.sv", "expand.sv"], cwd=folder, check=True)
    lines = subprocess.check_output(["vvp", "test_sim"], cwd=folder, text=True)
    words = [int(s, 16) for s in lines.splitlines()]
    compare(32, words[:len(HALVES)])
    compare(64, words[len(HALVES):])


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as tmp:
        main(Path(tmp))
