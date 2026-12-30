"""Build and differential-test emitted Syl RTL against pinned SoftFloat 3e."""

import argparse
import hashlib
import os
from pathlib import Path
import subprocess
import tempfile
import urllib.request
import zipfile

LAB = Path(__file__).resolve().parents[2]
SHA = "21130ce885d35c1fe73fc1e1bf2244178167e05c6747cad5f450cc991714c746"
URL = "https://www.jhauser.us/arithmetic/SoftFloat-3e.zip"


def run(*args, cwd=LAB):
    subprocess.run(args, cwd=cwd, check=True)


def test_profiles(tmp, args):
    archive = args.archive
    if archive is None:
        archive = tmp / "SoftFloat-3e.zip"
        urllib.request.urlretrieve(URL, archive)
    if hashlib.sha256(archive.read_bytes()).hexdigest() != SHA:
        raise ValueError("SoftFloat archive digest mismatch")
    with zipfile.ZipFile(archive) as source:
        source.extractall(tmp)
    sf = tmp / "SoftFloat-3e"
    build = sf / "build/Linux-x86_64-GCC"
    run("make", "-s", "-j2", "SPECIALIZE_TYPE=ARM-VFPv2-defaultNaN", cwd=build)
    for width, double in [(64, True), (32, False), (64, False)]:
        rtl = tmp / "FpUnit.sv"
        obj = tmp / f"v{width}_{int(double)}"
        run(os.getenv("SYLC", "sylc"), "--package-root", ".", "--top", "FpUnit",
            "--param", f"X={width}", "--param", f"D={str(double).lower()}",
            "cores/fp/unit.syl", "--out", rtl)
        run("verilator", "--cc", "--exe", "--build", "-j", "2", "--top-module", "FpUnit",
            "--Mdir", obj, "-Wno-WIDTHEXPAND", "-Wno-WIDTHTRUNC", "-Wno-UNOPTFLAT",
            "-CFLAGS", f"-I{sf}/source/include -DXLEN={width} -DHAS_D={int(double)}",
            rtl, LAB / "tests/fp/test_unit.cpp", build / "softfloat.a")
        run(obj / "VFpUnit", str(args.iterations), str(args.seed))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--archive", type=Path, help="offline SoftFloat-3e.zip")
    parser.add_argument("--iterations", type=int, default=1000)
    parser.add_argument("--seed", type=int, default=20261230)
    options = parser.parse_args()
    if options.iterations < 32:
        parser.error("use at least 32 iterations for corner cases")
    with tempfile.TemporaryDirectory() as directory:
        test_profiles(Path(directory), options)
