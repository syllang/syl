"""Check a concrete V1 custom integer binding without modifying the core."""
from hashlib import sha256
import os
from pathlib import Path
import shutil
import subprocess
import tempfile


PARAMETERS = ("X", "ADD4", "DUAL")
PROOF = (
    "read_verilog -defer -sv lanes.sv; prep -top LaneTest -flatten; check -assert; "
    "sat -enable_undef -set-def-inputs -show-inputs -show-outputs -verify -prove bad 0"
)


def settings(config):
    values = {key: str(config.get(key)).lower() for key in PARAMETERS}
    if (values["X"] not in {"32", "64"} or
            any(values[k] not in {"true", "false"} for k in ("ADD4", "DUAL"))):
        raise ValueError("V1_CONFIG requires X=32|64, ADD4=true|false and DUAL=true|false")
    return values


def run(tool, args, work, context):
    executable = shutil.which(tool)
    if not executable:
        raise ValueError(f"V1_UNPROVEN {context}: missing tool {tool}")
    try:
        result = subprocess.run([Path(executable).absolute(), *args], cwd=work,
                                stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                                text=True, timeout=30)
    except (OSError, subprocess.TimeoutExpired) as exc:
        raise ValueError(f"V1_UNPROVEN {context}: {tool} failed: {exc}") from exc
    if result.returncode:
        if "model found: FAIL" in result.stdout:
            details = [line.strip() for line in result.stdout.splitlines()
                       if line.strip().startswith("\\")]
            raise ValueError(
                f"V1_EXTENSION {context}: inspect LANE=0 and LANE=1. "
                "clash=1 means overlapping legal encodings return unequal values. "
                "unstable=1 means legal changes with operands. "
                "Use one architectural result for each encoding and decode from ins only.\n"
                + "\n".join(details))
        raise ValueError(f"V1_UNPROVEN {context}: {tool} failed\n{result.stdout[-1800:]}")
    return result.stdout


def verify(lab, config, compiler=None):
    values = settings(config)
    params = [f"{key}={value}" for key, value in values.items()]
    lab = Path(lab).resolve()
    binding = lab / "cores/riscv/bindings/extension.syl"
    context = f"{binding} {' '.join(params)}"
    for path in [binding, lab/"cores/riscv/execute.syl", lab/"cores/riscv/v1.syl"]:
        if not path.is_file():
            raise ValueError(f"V1_UNPROVEN {context}: missing {path}")
    with tempfile.TemporaryDirectory() as directory:
        work = Path(directory)
        shutil.copyfile(Path(__file__).with_name("checks")/"lanes.syl", work/"lanes.syl")
        args = ["emit", "--package-root", str(lab), "lanes.syl",
                "--top", "LaneTest", "--out", "lanes.sv"]
        for item in params:
            args.extend(["--param", item])
        run(compiler or os.environ.get("SYLC", "sylc"), args, work, context)
        rtl = (work/"lanes.sv").read_bytes()
        proof = run(os.environ.get("YOSYS", "yosys"), ["-p", PROOF], work, context)
        if "SAT proof finished - no model found: SUCCESS!" not in proof:
            raise ValueError(f"V1_UNPROVEN {context}: no completed proof from Yosys")
    obligations = ["operand-independent legal"]
    if values["DUAL"] == "true":
        obligations.append("same result on shared custom decode")
    return dict(check="V1_EXTENSION", binding=str(binding), params=values,
                rtl_sha256=sha256(rtl).hexdigest(), obligations=obligations)
