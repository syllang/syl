"""Compile the public geometry example and check its observed alias periods."""
import os
from pathlib import Path
import shutil
import subprocess
import tempfile

from test_lane_check import invoke, LAB

HERE = Path(__file__).resolve().parent
EXAMPLE = HERE/"example"


def exercise(work, width, shared, pred=None, source=None, error=None):
    custom = work/"inputs"
    # Keep the working copy editable even when the SDK is read-only.
    custom.mkdir()
    for role in ("predictor", "source", "policy"):
        shutil.copyfile(EXAMPLE/f"test_{role}.syl", custom/f"{role}.syl")
    policy = custom/"policy.syl"
    text = policy.read_text().replace("SHARED_BITS: nat = 4", f"SHARED_BITS: nat = {shared}")
    for role, bits in (("PREDICTOR", pred), ("SOURCE", source)):
        if bits is not None:
            key = f"{role}_BITS: nat = "
            text = text.replace(key+"SHARED_BITS", key+str(bits))
    policy.write_text(text)
    pkg = work/"pkg"
    invoke("--lab", LAB, "--bindings", custom, "--out", pkg)
    shutil.rmtree(custom)
    args = [os.environ.get("SYLC", "sylc"), "emit", "--package-root", pkg,
            pkg/"cores/riscv/v1.syl", "--top", "V1", "--param", f"X={width}", "--out", "v1.sv"]
    result = subprocess.run(args, cwd=work, text=True, capture_output=True)
    if error:
        assert result.returncode and error in result.stderr, result.stderr
        print("Rejected", shared, pred, source, error, flush=True)
        return
    assert result.returncode == 0, result.stderr
    subprocess.run(["iverilog", "-g2012", "-s", "test_geometry", "-o", "sim",
                    f"-DXLEN={width}", f"-DP_DEPTH={1 << (pred or shared)}",
                    f"-DS_DEPTH={1 << (source or shared)}", HERE/"test_geometry.sv", "v1.sv"],
                   cwd=work, check=True)
    subprocess.run(["vvp", "sim"], cwd=work, check=True)


if __name__ == "__main__":
    for x in (32, 64):
        for options in [dict(shared=4), dict(shared=1), dict(shared=2), dict(shared=5),
                        dict(shared=3, pred=5), dict(shared=3, source=5),
                        dict(shared=-1, error="negative natural"),
                        dict(shared=4, pred=0, error="positive natural bit width"),
                        dict(shared=4, source=0, error="positive natural bit width")]:
            with tempfile.TemporaryDirectory() as tmp:
                exercise(Path(tmp), x, **options)
