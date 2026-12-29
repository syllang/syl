"""Version 1 peer for Swap/MixedSwap (reference) or VendorRegister (extern)."""

import json
import sys


def run():
    q = "x" * 8
    for seq, line in enumerate(sys.stdin):
        try:
            request = json.loads(line)
            if request["version"] != 1 or request["seq"] != seq:
                raise ValueError("expected model v1 with consecutive sequence numbers")
            op = request["op"]
            outputs = {}
            if seq == 0 and op == "init":
                # MixedSwap already exchanges the nibbles before driving the IP.
                swap = request["role"] == "reference"
                names = ("Swap", "MixedSwap") if swap else ("VendorRegister",)
                if request["module"][-1] not in names or request["ports"]["d"]["width"] != 8:
                    raise ValueError("expected the byte register example")
            elif seq and op == "eval":
                if request["clock_changes"].get("clk") == {"from": "0", "to": "1"}:
                    pins = request["inputs"]
                    if pins["rst"] == "1":
                        q = "0" * 8
                    elif pins["rst"] != "0" or pins["en"] not in ("0", "1"):
                        raise ValueError("drive known controls at the rising edge")
                    elif pins["en"] == "1":
                        d = pins["d"]
                        q = d[4:] + d[:4] if swap else d
                outputs = {"q": q}
            elif not seq or op != "finish":
                raise ValueError("expected init, eval, finish")
            print(json.dumps({"version": 1, "seq": seq, "outputs": outputs}), flush=True)
            if op == "finish":
                return
        except (KeyError, TypeError, ValueError) as error:
            print(json.dumps({"version": 1, "seq": seq, "error": str(error)}), flush=True)
            return


if __name__ == "__main__":
    run()
