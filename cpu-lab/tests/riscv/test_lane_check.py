"""Independent install/verification cases for the public integer extension ABI."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile


KIT = Path(__file__).resolve().parents[2]
LAB = Path(os.environ.get("LAB", KIT)).resolve()
INSTALL = KIT/"cores/riscv/install.py"
INTERFACE = """
cell Extension<X: nat, ENABLE: bool, LANE: nat>(
    ins: in UInt<32>, a: in UInt<X>, b: in UInt<X>,
    legal: out Bit, value: out UInt<X>,
) {
    let wide_match = ins[6:0] eq 0x5b
    let narrow_match = wide_match and (ins[14:12] eq 3)
    if LANE == 0 {
        legal := wide_match
        value := a + b
    } else {
        legal := @claim
        value := @result
    }
}
"""


def invoke(*args, error=None, unavailable=False, tools=None):
    env = os.environ.copy()
    if unavailable:
        env["YOSYS"] = "/missing/v1-tool"
    env.update(tools or {})
    run = subprocess.run([sys.executable, "-B", INSTALL, *args], env=env,
                         capture_output=True, text=True, timeout=75)
    if error:
        assert run.returncode and error in run.stderr, (args, run)
    else:
        run.check_returncode()
    return run


def profile(x=32, dual=True, add4=False):
    return ["--param", f"X={x}", "--param", f"ADD4={str(add4).lower()}",
            "--param", f"DUAL={str(dual).lower()}"]


def main(folder):
    custom = folder/"custom"
    custom.mkdir()
    output = folder/"installed"
    install = ["--lab", LAB, "--bindings", custom, "--out", output]
    verify = ["--check-installed", output]

    def binding(claim, result):
        source = INTERFACE.replace("@claim", claim).replace("@result", result)
        (custom/"extension.syl").write_text(source)

    # A narrower decode overlaps the first one. Checking for identical
    # masks or comparing a few sample inputs cannot establish agreement.
    binding("narrow_match", "a xor b")
    rejected = invoke(*install, *profile(), error="V1_EXTENSION")
    assert "LANE=0" in rejected.stderr and "LANE=1" in rejected.stderr
    assert "\\ins" in rejected.stderr and "\\clash" in rejected.stderr
    assert not output.exists()
    invoke(*install, *profile()[:-2], error="V1_CONFIG")
    invoke(*install, *profile(), unavailable=True, error="V1_UNPROVEN")
    invoke(*install, *profile(), tools={"SYLC": "/missing/v1-tool"}, error="V1_UNPROVEN")
    assert not output.exists()
    copied = invoke(*install, unavailable=True)
    assert "V1_UNCHECKED" in copied.stderr
    invoke(*verify, *profile(64), error="V1_EXTENSION")
    invoke(*verify, *profile(64, dual=False))
    invoke(*verify, error="V1_CONFIG")
    invoke(*verify, *profile(), "--param", "X=64", error="V1_CONFIG")
    invoke(*verify, *profile(16), error="V1_CONFIG")
    absent = folder/"missing"
    invoke("--check-installed", absent, *profile(), error="V1_UNPROVEN")

    # Re-checking must inspect the installed bytes, not the input copy.
    installed = output/"cores/riscv/bindings/extension.syl"
    binding("narrow_match", "b + a")
    invoke(*verify, *profile(), error="V1_EXTENSION")
    installed.write_bytes((custom/"extension.syl").read_bytes())
    for x in (32, 64):
        result = json.loads(invoke(*verify, *profile(x)).stdout)
        assert result["binding"] == str(installed) and len(result["obligations"]) == 2
        invoke("--check-installed", LAB, *profile(x, add4=True))
    binding("ins[6:0] eq 0x2b", "a xor b")
    installed.write_bytes((custom/"extension.syl").read_bytes())
    invoke(*verify, *profile())
    binding("narrow_match and (a != 0)", "b + a")
    installed.write_bytes((custom/"extension.syl").read_bytes())
    failed = invoke(*verify, *profile(), error="V1_EXTENSION")
    assert "\\unstable" in failed.stderr

    # Disabled logic must not be compared. Check a genuinely enabled
    # conflict even if its two results differ only above bit 31.
    binding("narrow_match", "zext<X>(a[31:0] + b[31:0])")
    source = (custom/"extension.syl").read_text().replace(
        "legal := narrow_match", "if ENABLE { legal := narrow_match } else { legal := 0 }")
    installed.write_text(source)
    invoke(*verify, *profile(64, add4=False))
    invoke(*verify, *profile(32, add4=True))
    invoke(*verify, *profile(64, add4=True), error="V1_EXTENSION")
    checked = folder/"checked"
    report = invoke("--lab", LAB, "--bindings", custom, "--out", checked, *profile())
    assert json.loads(report.stdout)["binding"] == str(checked/"cores/riscv/bindings/extension.syl")
    # A process returning zero without a completed proof cannot certify a
    # package. Also exercise a real subprocess deadline using a sleeping tool.
    tool = folder/"test_tool"
    tool.write_text(f"#!{sys.executable}\n")
    tool.chmod(0o700)
    invoke(*verify, *profile(), tools={"YOSYS": str(tool)}, error="V1_UNPROVEN")
    tool.write_text(f"#!{sys.executable}\nimport time\ntime.sleep(60)\n")
    failed = invoke(*verify, *profile(), tools={"YOSYS": str(tool)}, error="V1_UNPROVEN")
    assert "timed out" in failed.stderr
    print("PASS concrete V1 lane semantics, purity, profile and installation checks")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as root:
        main(Path(root).resolve())
