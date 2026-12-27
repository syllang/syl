"""Run the Rust model in both directions against the Python peer."""

import json
import subprocess
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]


def executables():
    # Cargo's artifact paths honor target, profile and directory overrides.
    build = subprocess.run(
        [
            "cargo", "build", "--quiet", "--locked", "-p", "sylc",
            "--bin", "sylc", "--example", "model_register",
            "--message-format=json-render-diagnostics",
        ],
        cwd=ROOT,
        check=True,
        stdout=subprocess.PIPE,
        text=True,
    )
    artifacts = (json.loads(line) for line in build.stdout.splitlines())
    return {
        item["target"]["name"]: item["executable"]
        for item in artifacts if item.get("executable")
    }


def main():
    tools = executables()
    rust = tools["model_register"]
    python = "examples/models/register.py"
    for binding, reference in [(python, rust), (rust, python)]:
        trace = subprocess.run(
            [
                tools["sylc"], "sim", "examples/models/register.syl",
                "--top", "MixedSwap", "--stimulus", "examples/models/stimulus.json",
                "--extern-model", f"MixedSwap.ip={binding}",
                "--reference-model", reference,
            ],
            cwd=ROOT,
            text=True,
            check=True,
            stdout=subprocess.PIPE,
        )
        if trace.stdout.splitlines() != [
            "reference samples=19", "MixedSwap cycles=6", "q=10100101"
        ]:
            raise RuntimeError(f"unexpected simulation result {trace.stdout!r}")
    print("PASS Rust and Python register models")


if __name__ == "__main__":
    main()
