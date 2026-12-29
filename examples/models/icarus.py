"""Bind MixedSwap.ip to vendor_register.sv with Icarus Verilog on PATH."""

import json
import subprocess
import sys
import tempfile
from contextlib import ExitStack
from pathlib import Path


def serve(rtl):
    for seq, line in enumerate(sys.stdin):
        request = json.loads(line)
        if request["version"] != 1 or request["seq"] != seq:
            raise ValueError("expected model v1 with consecutive sequence numbers")
        op = request["op"]
        outputs = {}
        if seq == 0 and op == "init":
            if request["role"] != "extern" or request["module"][-1] != "VendorRegister":
                raise ValueError("bind this model to MixedSwap.ip")
            widths = {name: port["width"] for name, port in request["ports"].items()}
            if widths != {"clk": 1, "rst": 1, "en": 1, "d": 8, "q": 8}:
                raise ValueError("unexpected VendorRegister interface")
        elif seq and op == "eval":
            pins = request["inputs"]
            vector = "".join(pins[name] for name in ("clk", "rst", "en", "d"))
            print(vector, file=rtl.stdin, flush=True)
            outputs = {"q": rtl.stdout.readline().strip()}
        elif seq and op == "finish":
            rtl.stdin.close()
            if rtl.stdout.read() or rtl.wait() != 0:
                raise RuntimeError("unexpected Icarus output or exit status")
        else:
            raise ValueError("expected init, eval, finish")
        print(json.dumps({"version": 1, "seq": seq, "outputs": outputs}), flush=True)
        if op == "finish":
            return


def main():
    source = Path(__file__).parent
    with ExitStack() as processes:
        with tempfile.TemporaryDirectory() as tmp:
            image = Path(tmp) / "register.vvp"
            subprocess.run(
                [
                    "iverilog", "-g2012", "-s", "RegisterBridge", "-o", image,
                    source / "vendor_register.sv", source / "register_bridge.sv",
                ],
                check=True,
                stdout=sys.stderr,
            )
            rtl = processes.enter_context(subprocess.Popen(
                ["vvp", "-i", "-N", image],
                stdin=subprocess.PIPE,
                stdout=subprocess.PIPE,
                text=True,
            ))
            if rtl.stdout.readline().strip() != "ready":
                raise RuntimeError("Icarus did not initialize")
        # The image is already loaded. Remove it even if the trace later fails.
        serve(rtl)


if __name__ == "__main__":
    main()
